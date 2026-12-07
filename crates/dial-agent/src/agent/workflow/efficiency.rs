//! Provider-neutral request economy measurements. Bytes are projections, never billed tokens.
use crate::agent::window::context_meter::RequestOverhead;
use crate::{config::types::EfficiencyConfig, tools};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

mod commands;
pub(in crate::agent) use commands::broad_check;
pub(in crate::agent) use commands::compact_command;

/// Bounded controller-observed call identities, not evidence freshness or model comprehension.
#[derive(Default, Serialize, Deserialize)]
pub(in crate::agent) struct Inspections {
    signatures: BTreeSet<String>,
    pub truncated: bool,
}
impl Inspections {
    const LIMIT: usize = 256;

    fn signature(call: &crate::llm::ToolCall) -> Option<String> {
        if !matches!(call.name.as_str(), "read" | "grep" | "glob" | "find") {
            return None;
        }
        use sha2::Digest;
        let bytes = serde_json::to_vec(&(&call.name, &call.arguments)).ok()?;
        Some(crate::hex(&sha2::Sha256::digest(bytes)))
    }

    pub fn record(&mut self, call: &crate::llm::ToolCall) {
        if let Some(signature) = Self::signature(call) {
            self.insert(signature);
        }
    }

    fn insert(&mut self, signature: String) {
        if self.signatures.len() < Self::LIMIT || self.signatures.contains(&signature) {
            self.signatures.insert(signature);
        } else {
            self.truncated = true;
        }
    }

    pub fn extend(&mut self, other: Self) {
        self.truncated |= other.truncated;
        for signature in other.signatures {
            self.insert(signature);
        }
    }
}

/// Inclusive operation costs. Nested operations overlap and must not be summed as wall time.
#[derive(Default, Serialize)]
pub(in crate::agent) struct OperationTiming {
    pub calls: u64,
    pub elapsed_us: u64,
}

/// Controller scheduling observations. Work time is inclusive, not elapsed speedup.
#[derive(Default, Debug, Serialize, Deserialize)]
pub(in crate::agent) struct Scheduling {
    pub groups: BTreeMap<String, GroupTiming>,
    pub barriers: BTreeMap<String, u64>,
    /// Barriers closed by a specific call, keyed `reason:tool`. A prefix ended by the reply or the
    /// concurrency limit has no closing call and appears only in `barriers`.
    #[serde(default)]
    pub barrier_tools: BTreeMap<String, u64>,
    pub early_reads_started: u64,
    pub early_reads_reused: u64,
    pub early_reads_discarded: u64,
    /// Sum of each reply's longest reused read overlap with model streaming, not speedup.
    #[serde(default)]
    pub early_read_overlap_us: u64,
    #[serde(default)]
    pub early_reads_invalidated: u64,
    #[serde(default)]
    pub early_reads_retry_discarded: u64,
}
#[derive(Default, Debug, Serialize, Deserialize)]
pub(in crate::agent) struct GroupTiming {
    pub groups: u64,
    pub calls: u64,
    pub sizes: BTreeMap<usize, u64>,
    pub elapsed_us: u64,
    /// Inclusive sum of per-call observations, never elapsed time or measured speedup.
    /// Unknown if any group's samples are missing, invalid or not one per declared call.
    #[serde(default)]
    pub work_us: Option<u64>,
}
impl Scheduling {
    pub fn group(
        &mut self,
        kind: &str,
        size: usize,
        elapsed: std::time::Duration,
        seconds: impl Iterator<Item = f64>,
    ) {
        let mut observations = 0_usize;
        let mut work_us = Some(0_u64);
        for seconds in seconds {
            observations = observations.saturating_add(1);
            work_us = work_us.and_then(|total| {
                (seconds.is_finite() && seconds >= 0.0)
                    .then(|| total.saturating_add((seconds * 1_000_000.0) as u64))
            });
        }
        if observations != size {
            work_us = None;
        }
        let group = self.groups.entry(kind.to_owned()).or_default();
        group.work_us = if group.groups == 0 {
            work_us
        } else {
            group.work_us.zip(work_us).map(|(a, b)| a.saturating_add(b))
        };
        group.groups = group.groups.saturating_add(1);
        group.calls = group.calls.saturating_add(size as u64);
        let count = group.sizes.entry(size).or_default();
        *count = count.saturating_add(1);
        group.elapsed_us = group
            .elapsed_us
            .saturating_add(elapsed.as_micros().min(u128::from(u64::MAX)) as u64);
    }
    pub fn extend(&mut self, other: Self) {
        for (kind, timing) in other.groups {
            let group = self.groups.entry(kind).or_default();
            if timing.groups > 0 {
                group.work_us = if group.groups == 0 {
                    timing.work_us
                } else {
                    group
                        .work_us
                        .zip(timing.work_us)
                        .map(|(a, b)| a.saturating_add(b))
                };
            }
            group.groups = group.groups.saturating_add(timing.groups);
            group.calls = group.calls.saturating_add(timing.calls);
            group.elapsed_us = group.elapsed_us.saturating_add(timing.elapsed_us);
            for (size, count) in timing.sizes {
                let entry = group.sizes.entry(size).or_default();
                *entry = entry.saturating_add(count);
            }
        }
        for (reason, count) in other.barriers {
            let entry = self.barriers.entry(reason).or_default();
            *entry = entry.saturating_add(count);
        }
        for (key, count) in other.barrier_tools {
            let entry = self.barrier_tools.entry(key).or_default();
            *entry = entry.saturating_add(count);
        }
        self.early_reads_started = self
            .early_reads_started
            .saturating_add(other.early_reads_started);
        self.early_reads_reused = self
            .early_reads_reused
            .saturating_add(other.early_reads_reused);
        self.early_reads_discarded = self
            .early_reads_discarded
            .saturating_add(other.early_reads_discarded);
        self.early_read_overlap_us = self
            .early_read_overlap_us
            .saturating_add(other.early_read_overlap_us);
        self.early_reads_invalidated = self
            .early_reads_invalidated
            .saturating_add(other.early_reads_invalidated);
        self.early_reads_retry_discarded = self
            .early_reads_retry_discarded
            .saturating_add(other.early_reads_retry_discarded);
    }
    /// Count one closed prefix; `tool` names the call that closed it, when one did.
    pub fn barrier(&mut self, reason: &str, tool: Option<&str>) {
        *self.barriers.entry(reason.to_owned()).or_default() += 1;
        if let Some(tool) = tool {
            *self
                .barrier_tools
                .entry(format!("{reason}:{tool}"))
                .or_default() += 1;
        }
    }
    pub fn stream(&mut self, started: u64, reused: u64) {
        self.early_reads_started += started;
        self.early_reads_reused += reused;
        self.early_reads_discarded += started.saturating_sub(reused);
    }
}

#[derive(Default, Serialize)]
pub(in crate::agent) struct Metrics {
    #[serde(skip)]
    pub scheduling: Scheduling,
    #[serde(skip)]
    pub worker_scheduling: Scheduling,
    pub questions_before_investigation: u64,
    pub completion_nudges: u64,
    pub incomplete_stops: u64,
    pub full_builds: u64,
    pub delivered_answer_bytes: u64,
    pub requests: u64,
    pub lightweight_requests: u64,
    /// Observed controller phases, not a judgment that a request was avoidable.
    pub requests_by_phase: BTreeMap<String, u64>,
    pub requests_before_first_workspace_change_result: u64,
    pub prefix_invalidations: BTreeMap<String, u64>,
    pub stable_message_bytes: u64,
    pub changed_message_bytes: u64,
    pub observed_reply_text_bytes: u64,
    pub observed_tool_argument_bytes: u64,
    /// Decoded replies that carried tool calls, and the calls they carried.
    pub tool_rounds: u64,
    pub tool_round_calls: u64,
    /// Replies that carried exactly one call, by tool. Observed counts, not a judgment that the
    /// call could have shared a reply: its arguments may have depended on the previous result.
    pub single_call_rounds: BTreeMap<String, u64>,
    pub recovery_attempts: BTreeMap<String, u64>,
    /// Explicit controller-observed events, not inferred corrections or judgments of user intent.
    pub interventions: BTreeMap<&'static str, u64>,
    pub backend_operations: std::cell::RefCell<BTreeMap<&'static str, OperationTiming>>,
    pub system_bytes: u64,
    pub history_bytes: u64,
    pub request_tail_bytes: u64,
    pub tool_schema_bytes: u64,
    pub full_result_bytes: u64,
    pub visible_result_bytes: u64,
    pub reduced_results: u64,
    pub failed_tool_results: u64,
    pub delivered_worker_results: u64,
    pub parent_inspections_matching_delivered_workers: u64,
    pub worker_inspection_coverage_truncated: bool,
    pub first_tool_result_ms: Option<u64>,
    pub first_workspace_change_result_ms: Option<u64>,
    /// Reads answered from rows the model already held, by kind (`pointer`, `delta`, `narrowed`).
    pub read_reuse: BTreeMap<String, u64>,
    /// Source lines those reads did not resend, and bytes a pointer replaced.
    pub read_lines_reused: u64,
    pub read_bytes_saved: u64,
    #[serde(skip)]
    worker_inspections: Inspections,
    #[serde(skip)]
    delivered_worker_ids: BTreeSet<String>,
}
impl Metrics {
    pub fn backend_operation(&self, name: &'static str, elapsed: std::time::Duration) {
        let mut operations = self.backend_operations.borrow_mut();
        let timing = operations.entry(name).or_default();
        timing.calls = timing.calls.saturating_add(1);
        timing.elapsed_us = timing
            .elapsed_us
            .saturating_add(elapsed.as_micros().min(u128::from(u64::MAX)) as u64);
    }

    pub fn tool_result(
        &mut self,
        call: &crate::llm::ToolCall,
        changed: bool,
        elapsed: std::time::Duration,
    ) {
        let ms = elapsed.as_millis().min(u128::from(u64::MAX)) as u64;
        self.first_tool_result_ms.get_or_insert(ms);
        if changed {
            self.first_workspace_change_result_ms.get_or_insert(ms);
        }
        self.inspection(call);
    }
    /// Exact call overlap after delivery is observable; whether repetition was necessary is not.
    pub fn inspection(&mut self, call: &crate::llm::ToolCall) {
        if Inspections::signature(call)
            .is_some_and(|signature| self.worker_inspections.signatures.contains(&signature))
        {
            self.parent_inspections_matching_delivered_workers += 1;
        }
    }

    pub fn worker_results(&mut self, value: &Value) {
        if let Some(jobs) = value.as_array().or_else(|| value["jobs"].as_array()) {
            for job in jobs {
                self.worker_results(job);
            }
            return;
        }
        if !matches!(
            value["status"].as_str(),
            Some("done" | "completed" | "failed" | "cancelled" | "incomplete")
        ) {
            return;
        }
        if let Some(id) = value["execution_id"]
            .as_str()
            .or_else(|| value["id"].as_str())
        {
            if self.delivered_worker_ids.contains(id) {
                return;
            }
            if self.delivered_worker_ids.len() >= Inspections::LIMIT {
                self.worker_inspection_coverage_truncated = true;
                return;
            }
            self.delivered_worker_ids.insert(id.to_owned());
        }
        self.delivered_worker_results += 1;
        if let Some(scheduling) = value
            .get("scheduling")
            .and_then(|value| serde_json::from_value::<Scheduling>(value.clone()).ok())
        {
            self.worker_scheduling.extend(scheduling);
        }
        if let Some(inspections) = value
            .get("inspections")
            .and_then(|value| serde_json::from_value::<Inspections>(value.clone()).ok())
        {
            self.worker_inspections.extend(inspections);
            self.worker_inspection_coverage_truncated |= self.worker_inspections.truncated;
        }
    }
    pub fn request(
        &mut self,
        overhead: &RequestOverhead,
        lightweight: bool,
        phase: crate::config::adaptive::Phase,
    ) {
        self.requests += 1;
        self.lightweight_requests += u64::from(lightweight);
        *self
            .requests_by_phase
            .entry(phase.label().to_owned())
            .or_default() += 1;
        if self.first_workspace_change_result_ms.is_none() {
            self.requests_before_first_workspace_change_result += 1;
        }
        self.tool_schema_bytes += overhead.tool_schema_bytes as u64;
        self.system_bytes += overhead.economy_system_bytes as u64;
        self.request_tail_bytes += overhead.request_tail_bytes as u64;
        self.history_bytes += overhead.history_bytes as u64;
    }
    pub fn prefix(&mut self, prefix: &crate::agent::window::request_prefix::Observation) {
        self.backend_operation(
            "request_prefix",
            std::time::Duration::from_micros(prefix.elapsed_us),
        );
        *self
            .prefix_invalidations
            .entry(prefix.invalidation.as_str().to_owned())
            .or_default() += 1;
        self.stable_message_bytes += prefix.stable_message_bytes as u64;
        self.changed_message_bytes += prefix.changed_message_bytes as u64;
    }

    /// Decoded replies observed at the generation event; excludes hidden reasoning and errors
    /// without a decoded reply. Arguments are serialized JSON bytes, not raw provider output.
    pub fn generation(&mut self, reply: &crate::llm::Reply) {
        self.observed_reply_text_bytes += reply.text.len() as u64;
        self.observed_tool_argument_bytes += reply
            .tool_calls
            .iter()
            .map(|call| crate::llm::wire::json_bytes(&call.arguments) as u64)
            .sum::<u64>();
        if reply.tool_calls.is_empty() {
            return;
        }
        self.tool_rounds += 1;
        self.tool_round_calls += reply.tool_calls.len() as u64;
        if let [only] = reply.tool_calls.as_slice() {
            *self
                .single_call_rounds
                .entry(only.name.clone())
                .or_default() += 1;
        }
    }

    pub fn recovery(&mut self, kind: &'static str) {
        *self.recovery_attempts.entry(kind.to_owned()).or_default() += 1;
    }
    pub fn intervention(&mut self, event: &'static str) {
        let count = self.interventions.entry(event).or_default();
        *count = count.saturating_add(1);
    }
    pub fn result(&mut self, full: &str, visible: &str) {
        self.full_result_bytes += full.len() as u64;
        self.visible_result_bytes += visible.len() as u64;
        self.reduced_results += u64::from(visible.len() < full.len());
    }
    /// One read answered (wholly or partly) from rows the model already held.
    pub fn read_reuse(&mut self, kind: &str, covered_lines: u64, saved_bytes: u64) {
        *self.read_reuse.entry(kind.to_owned()).or_default() += 1;
        self.read_lines_reused = self.read_lines_reused.saturating_add(covered_lines);
        self.read_bytes_saved = self.read_bytes_saved.saturating_add(saved_bytes);
    }
}

/// Add an ambient block only if it is absent from the current model-visible branch. Looking at
/// live history rather than a session-wide seen set lets compaction or branching re-admit it.
/// Earlier messages are never rewritten, preserving their cacheable prefix and archived evidence.
pub(in crate::agent) fn append_ambient(context: &mut String, block: &str, history: &[Value]) {
    if block.trim().is_empty() || context.contains(block) {
        return;
    }
    let contains = |needle: &str| {
        ambient_contains(context, needle)
            || history.iter().any(|message| {
                message["dial_recall"]
                    .as_str()
                    .is_some_and(|text| ambient_contains(text, needle))
                    || message["content"]
                        .as_str()
                        .is_some_and(|text| ambient_contains(text, needle))
                    || message["content"].as_array().is_some_and(|parts| {
                        parts.iter().any(|part| {
                            part["text"]
                                .as_str()
                                .is_some_and(|text| ambient_contains(text, needle))
                        })
                    })
            })
    };
    if contains(block) {
        return;
    }
    let block = novel_ambient(block, &contains);
    if block.is_empty() {
        return;
    }
    if !context.is_empty() {
        context.push_str("\n\n");
    }
    context.push_str(&block);
}

fn ambient_contains(text: &str, needle: &str) -> bool {
    if text.contains(needle) {
        return true;
    }
    // JSON maps may have different key order after transcript persistence. Compare whole note
    // records, never IDs alone, so corrected content/provenance is admitted again.
    let Ok(record) = serde_json::from_str::<Value>(needle) else {
        return false;
    };
    text.lines().any(|line| {
        serde_json::from_str::<Value>(line)
            .ok()
            .is_some_and(|value| {
                value["entries"]
                    .as_array()
                    .is_some_and(|entries| entries.contains(&record))
            })
    })
}

/// Only shorten built-in edits when the complete raw result was retained. The producer's validated
/// projection keeps fresh anchors; UI/raw evidence still contain the diff representation.
pub(in crate::agent) fn edit_result(
    tool: &str,
    output: &crate::runtime::tool_output::ToolOutput,
    retained: bool,
) -> Option<String> {
    if tool != "edit" || !retained {
        return None;
    }
    let message = crate::tools::surface::outcome::message_for(tool, "", output);
    let text = message["content"].as_str()?;
    (text != output.text).then(|| text.to_owned())
}

/// Deduplicate exact records rather than entire changing bundles. Full record bytes (including
/// revisions and source digests) must match; a summary or an ID alone is never sufficient.
fn novel_ambient(block: &str, contains: &dyn Fn(&str) -> bool) -> String {
    if block.starts_with("Task architecture context ")
        && let Some(at) = block.find("Saved codebase understanding ")
    {
        let (architecture, sources) = block.split_at(at);
        let sources = novel_ambient(sources, contains);
        return if contains(architecture.trim_end()) {
            sources
        } else {
            format!("{architecture}{sources}")
        };
    }
    if block.starts_with("Relevant persistent notes ")
        && let Some((header, body)) = block.split_once('\n')
        && let Ok(mut value) = serde_json::from_str::<Value>(body)
        && let Some(entries) = value.get_mut("entries").and_then(Value::as_array_mut)
    {
        entries.retain(|entry| !contains(&entry.to_string()));
        return if entries.is_empty() {
            String::new()
        } else {
            format!("{header}\n{value}")
        };
    }
    if !block.starts_with("Saved codebase understanding ") {
        return block.to_owned();
    }
    let mut removed = false;
    let mut kept_data = false;
    let mut lines = Vec::new();
    for line in block.lines() {
        let record = ["Finding ", "Source ", "Architecture source "]
            .iter()
            .any(|prefix| {
                line.strip_prefix(prefix).is_some_and(|json| {
                    serde_json::from_str::<Value>(json).is_ok_and(|value| value.is_object())
                })
            });
        if record && contains(line) {
            removed = true;
            continue;
        }
        kept_data |= !line.is_empty()
            && !line.starts_with("Saved codebase understanding ")
            && !line.starts_with("Ambient brief:");
        lines.push(line);
    }
    if removed && !kept_data {
        String::new()
    } else if removed {
        format!("{}\n", lines.join("\n"))
    } else {
        block.to_owned()
    }
}

/// Normalize an optional byte cap for composition: zero means no cap.
pub(in crate::agent) fn byte_limit(limit: usize) -> usize {
    if limit == 0 { usize::MAX } else { limit }
}

pub(in crate::agent) fn preview_limit(
    config: &EfficiencyConfig,
    window: u32,
    tool: &str,
    failed: bool,
    retained: bool,
) -> usize {
    let original = tools::preview_limit(window, tool, failed, retained);
    if !config.enabled
        || failed
        || !retained
        || matches!(
            tool,
            "read"
                | "edit"
                | "write"
                | "edit_preview"
                | "tool_load"
                | "tool_search"
                | "todo"
                | "finish"
                | "codebase_memory"
        )
    {
        original
    } else {
        original.min(byte_limit(config.tool_preview_bytes))
    }
}

/// Tighter inline tool-result cap for local models when complete output is retained as an artifact,
/// keeping per-step prefill fast while preserving lossless `artifact://` retrieval via `read`.
pub(in crate::agent) const LOCAL_TOOL_PREVIEW_BYTES: usize = 16 * 1024;

/// Same as [`preview_limit`], additionally capping non-error, non-mutation retained outputs to
/// [`LOCAL_TOOL_PREVIEW_BYTES`] on local routes so huge reads/logs do not slow every future step.
pub(in crate::agent) fn local_preview_limit(
    config: &EfficiencyConfig,
    window: u32,
    tool: &str,
    failed: bool,
    retained: bool,
    local: bool,
) -> usize {
    let base = preview_limit(config, window, tool, failed, retained);
    if !local
        || failed
        || !retained
        || matches!(
            tool,
            "edit"
                | "write"
                | "ast_edit"
                | "edit_preview"
                | "revert_edit"
                | "tool_load"
                | "tool_search"
                | "todo"
                | "finish"
                | "ask"
                | "codebase_memory"
        )
    {
        base
    } else {
        base.min(LOCAL_TOOL_PREVIEW_BYTES)
    }
}

/// Visible body of one tool result, shared by the parent and child controllers so each clips against
/// the window of the model that reads it. A replacement body (investigation advice or a read pointer)
/// stands for the result and is never clipped itself. Returns the body and whether the complete
/// result had to be dropped to fit `limit`.
pub(in crate::agent) fn visible_result(
    text: &str,
    limit: usize,
    replacement: Option<String>,
) -> (String, bool) {
    match replacement {
        Some(body) => (body, false),
        None => (
            crate::agent::safety::guard::clip_evidence(text, limit),
            text.len() > limit,
        ),
    }
}

/// Appends the complete-evidence link only when the visible body dropped content, or when it is
/// investigation advice that refers to the retained result. An unclipped result carries no link.
pub(in crate::agent) fn evidence_link(body: &mut String, uri: &str, dropped: bool) {
    if dropped || body.starts_with("[Investigation check") {
        body.push_str(&format!(
            "\n[Complete tool evidence: {uri}; retrieve with read]"
        ));
    }
}

#[cfg(test)]
mod tests;
