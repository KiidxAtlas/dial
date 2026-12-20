//! Main-agent tool trace: schemas offered on successful replies, calls admitted to dispatch, and a
//! bounded per-call record. Worker, extension and compaction-internal calls are outside this trace.
//! Records hold digests and names only: raw argument values and tool output never enter the trace.
use crate::telemetry::ToolErrorClass;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Most per-call records one main-agent run keeps. Later calls only increment `calls_omitted`.
pub const MAX_CALL_RECORDS: usize = 256;
/// Tool name used when the model named a tool that was not offered on the request.
pub const UNOFFERED_TOOL: &str = "unoffered";

/// A family and action returned by the trusted public-route adapter, never by the model.
pub(in crate::agent) type PublicAction = (&'static str, &'static str);

/// One call that reached the dispatcher, in arrival order.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ToolCallRecord {
    /// 1-based position among main-agent calls that reached dispatch.
    pub ordinal: u64,
    /// Offered tool name, or `unoffered` for any other name.
    pub tool: String,
    /// SHA-256 of the canonical argument JSON. Stable across identical inputs; values are not kept.
    pub input_sha256: String,
    /// Top-level argument names that the offered schema declares, sorted. Names the model invented
    /// are never kept, because a key name can carry a secret as readily as a value.
    pub input_keys: Vec<String>,
    /// Top-level argument names the schema does not declare; only their count is recorded.
    pub input_keys_omitted: u64,
    /// Wall time of the dispatch that produced the result; 0 when nothing ran.
    pub duration_ms: u64,
    /// `ok` or `error`, from the result the model received.
    pub outcome: &'static str,
    /// False for form rejections, pre-dispatch skips and results served from a cache.
    pub executed: bool,
    /// `reused` when a read was answered from the held result; otherwise `none`.
    pub cache: &'static str,
    /// SHA-256 of the error text when `outcome` is `error`. The text itself is never recorded.
    pub error_sha256: Option<String>,
    /// Closed label derived from typed execution facts, never the text hashed above.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_class: Option<ToolErrorClass>,
}

/// What the dispatcher observed for one call, passed as one value to keep recording uniform.
pub struct CallObservation<'a> {
    /// Argument names the offered schema declares for this tool; empty when it was not offered.
    pub known_keys: &'a [String],
    pub tool: &'a str,
    pub offered: bool,
    pub arguments: &'a Value,
    pub seconds: f64,
    pub is_error: bool,
    pub error_text: &'a str,
    pub error_class: Option<ToolErrorClass>,
    pub executed: bool,
    pub reused: bool,
}

/// Main generation windows are serial. Never add sibling tool durations (or streamed reads)
/// to these intervals. Missing reply usage poisons only the affected total, not the others.
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Eq, Default)]
pub struct RecoveryWindow {
    pub requests: u64,
    pub elapsed_us: u64,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub estimated_cost_nano_usd: Option<u64>,
    pub tool_attempts: u64,
}

impl RecoveryWindow {
    fn observe(
        &mut self,
        elapsed: std::time::Duration,
        reply: Option<&crate::llm::Reply>,
        cost: Option<f64>,
    ) {
        let add = |total: Option<u64>, amount: Option<u64>| {
            if self.requests == 0 {
                amount
            } else {
                total?.checked_add(amount?)
            }
        };
        self.input_tokens = add(self.input_tokens, reply.and_then(|r| r.prompt_tokens));
        self.output_tokens = add(self.output_tokens, reply.and_then(|r| r.completion_tokens));
        self.reasoning_tokens = add(
            self.reasoning_tokens,
            reply.and_then(|r| r.reasoning_tokens),
        );
        let nanos = cost
            .map(|usd| (usd * 1e9).round())
            .filter(|n| *n >= 0.0 && *n < u64::MAX as f64);
        self.estimated_cost_nano_usd = add(self.estimated_cost_nano_usd, nanos.map(|n| n as u64));
        self.elapsed_us = self
            .elapsed_us
            .saturating_add(elapsed.as_micros().try_into().unwrap_or(u64::MAX));
        self.requests += 1;
    }
}

#[derive(Debug, Default, Clone, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct RecoveryCounts {
    pub constrained_repair: RecoveryWindow,
    pub after_tool_error: RecoveryWindow,
    pub local_corrections: u64,
    pub corrected_successes: u64,
    pub withheld_repeats: u64,
}

#[derive(Debug, Clone, Copy)]
enum Window {
    Repair,
    Adjacent,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct ToolTraceCounts {
    pub recovery: RecoveryCounts,
    #[serde(skip)]
    active: Option<Window>,
    /// Main-agent replies received, including text-only and portable-guidance-discarded replies.
    /// Stream failures, pre-reply regenerations and reasoning interceptions are outside this count.
    pub successful_requests: u64,
    /// Requests whose offered wire schema set named each tool; one count per request per tool.
    pub offered: BTreeMap<String, u64>,
    /// Projected function objects only, excluding native routing metadata and array framing.
    pub function_bytes: BTreeMap<String, u64>,
    /// Requests whose native offered schema set named each internal tool, aligned with `invoked`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub offered_native: BTreeMap<String, u64>,
    /// Admitted calls that reached dispatch, per tool. Rejected forms and pre-dispatch skips are excluded.
    pub invoked: BTreeMap<String, u64>,
    /// Exact public operation admitted to its owner, separate from the original tool counts.
    pub invoked_actions: BTreeMap<String, u64>,
    /// Every call that reached dispatch, including rejected, skipped and reused ones, up to
    /// `MAX_CALL_RECORDS`. Use `invoked` for execution counts; this list explains each call.
    pub calls: Vec<ToolCallRecord>,
    /// Calls seen after `calls` filled up.
    pub calls_omitted: u64,
}

impl ToolTraceCounts {
    fn window(&mut self) -> Option<&mut RecoveryWindow> {
        match self.active? {
            Window::Repair => Some(&mut self.recovery.constrained_repair),
            Window::Adjacent => Some(&mut self.recovery.after_tool_error),
        }
    }

    pub(in crate::agent) fn generation(
        &mut self,
        repairing: bool,
        adjacent: bool,
        elapsed: std::time::Duration,
        reply: Option<&crate::llm::Reply>,
        price: impl FnOnce(&crate::llm::Reply) -> Option<f64>,
    ) {
        self.active = if repairing {
            Some(Window::Repair)
        } else if adjacent {
            Some(Window::Adjacent)
        } else {
            None
        };
        if let Some(window) = self.window() {
            window.observe(elapsed, reply, reply.and_then(price));
        }
    }

    pub fn record_offered(&mut self, schemas: &[Value]) {
        self.successful_requests += 1;
        let mut names = BTreeSet::new();
        for schema in schemas {
            let function = &schema["function"];
            if let Some(name) = function["name"].as_str() {
                names.insert(name);
                *self.function_bytes.entry(name.to_owned()).or_default() +=
                    crate::llm::wire::json_bytes(function) as u64;
            }
        }
        for name in names {
            *self.offered.entry(name.to_owned()).or_default() += 1;
        }
    }

    pub fn record_offered_native(&mut self, schemas: &[Value]) {
        let names: BTreeSet<&str> = schemas
            .iter()
            .filter_map(|schema| schema["function"]["name"].as_str())
            .collect();
        for name in names {
            *self.offered_native.entry(name.to_owned()).or_default() += 1;
        }
    }

    pub fn record_invoked(&mut self, name: &str) {
        *self.invoked.entry(name.to_owned()).or_default() += 1;
    }

    pub(in crate::agent) fn record_invoked_action(&mut self, (family, action): PublicAction) {
        *self
            .invoked_actions
            .entry(format!("{family}.{action}"))
            .or_default() += 1;
    }

    pub fn record_call(&mut self, observation: CallObservation<'_>) {
        if let Some(window) = self.window() {
            window.tool_attempts += 1;
        }
        if self.calls.len() >= MAX_CALL_RECORDS {
            self.calls_omitted += 1;
            return;
        }
        let mut input_keys: Vec<String> = Vec::new();
        let mut input_keys_omitted = 0;
        for key in observation
            .arguments
            .as_object()
            .into_iter()
            .flat_map(|object| object.keys())
        {
            if observation.known_keys.contains(key) {
                input_keys.push(key.clone());
            } else {
                input_keys_omitted += 1;
            }
        }
        input_keys.sort();
        let error_sha256 = observation.is_error.then(|| digest(observation.error_text));
        self.calls.push(ToolCallRecord {
            ordinal: self.calls.len() as u64 + self.calls_omitted + 1,
            tool: if observation.offered {
                observation.tool.to_owned()
            } else {
                UNOFFERED_TOOL.to_owned()
            },
            input_sha256: digest(&observation.arguments.to_string()),
            input_keys,
            input_keys_omitted,
            duration_ms: (observation.seconds.max(0.0) * 1000.0).round() as u64,
            outcome: if observation.is_error { "error" } else { "ok" },
            executed: observation.executed,
            cache: if observation.reused { "reused" } else { "none" },
            error_sha256,
            error_class: observation.error_class,
        });
    }
}

fn digest(text: &str) -> String {
    dial_core::sha256_hex(text.as_bytes())
}

#[cfg(test)]
mod tests;
