//! Display-only context telemetry. Provider accounting remains separate from estimates.
use crate::agent::compact::compaction::RequestAccounting;
use crate::agent::window::context_breakdown::ContextBreakdown;
use crate::agent::workflow::evidence;
use crate::{llm::Chat, storage::session::Session};

#[derive(Default)]
pub(in crate::agent) struct ContextMeter {
    prompt: u64,
    request_estimate: u64,
    reported: bool,
    rebased: bool,
    anchor: usize,
    /// Categories of the last request sent; `None` until one has been built.
    breakdown: Option<ContextBreakdown>,
}

/// Reuse the context budget estimates; no extra tokenization or billing inference.
/// Fixed includes system, tool schemas and all other non-history (tail) messages.
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub(in crate::agent) struct TokenEstimates {
    pub estimated_fixed_tokens: u64,
    pub estimated_system_tokens: u64,
    pub estimated_tool_schema_tokens: u64,
    pub estimated_request_tail_tokens: u64,
    pub estimated_history_tokens: u64,
}

/// Disjoint provider-neutral wire byte estimates, not tokenizer counts or billed usage.
#[derive(Default, serde::Serialize)]
pub(in crate::agent) struct RequestOverhead {
    pub system_bytes: usize,
    pub tool_schema_bytes: usize,
    pub tool_result_bytes: usize,
    pub task_context_bytes: usize,
    pub conversation_bytes: usize,
    #[serde(skip)]
    pub economy_system_bytes: usize,
    #[serde(skip)]
    pub system_by_band: std::collections::BTreeMap<crate::llm::prompt::Band, usize>,
    #[serde(skip)]
    pub history_bytes: usize,
    #[serde(skip)]
    pub request_tail_bytes: usize,
    #[serde(skip)]
    pub breakdown: ContextBreakdown,
    #[serde(skip)]
    pub estimates: TokenEstimates,
    #[serde(skip)]
    pub draft_projection: evidence::DraftProjection,
    #[serde(skip)]
    pub guidance_priority: Option<&'static str>,
    #[serde(skip)]
    pub artifact_guidance: Option<&'static str>,
}

impl RequestOverhead {
    #[cfg(test)]
    pub fn total(&self) -> usize {
        self.system_bytes
            + self.tool_schema_bytes
            + self.tool_result_bytes
            + self.task_context_bytes
            + self.conversation_bytes
    }
}

pub(in crate::agent) fn overhead(
    request: &Chat,
    accounting: &RequestAccounting,
) -> RequestOverhead {
    assert_eq!(
        request.messages.len(),
        accounting.messages.len(),
        "accounting must cover every message"
    );
    assert_eq!(
        request.tools.len(),
        accounting.tool_bytes.len(),
        "accounting must cover every tool"
    );
    let mut out = RequestOverhead {
        tool_schema_bytes: accounting.tool_bytes.iter().sum(),
        estimates: TokenEstimates {
            estimated_fixed_tokens: accounting.fixed_tokens,
            estimated_system_tokens: accounting.system_tokens,
            estimated_tool_schema_tokens: accounting.tool_schema_tokens,
            estimated_request_tail_tokens: accounting
                .fixed_tokens
                .saturating_sub(accounting.system_tokens)
                .saturating_sub(accounting.tool_schema_tokens),
            estimated_history_tokens: accounting.tokens.saturating_sub(accounting.fixed_tokens),
        },
        ..Default::default()
    };
    out.breakdown.add_tool_bytes(&accounting.tool_bytes);
    for (message, &parts) in request.messages.iter().zip(&accounting.messages) {
        let bytes = parts.total();
        out.breakdown.add_message(message, parts);
        if matches!(message["role"].as_str(), Some("system" | "developer")) {
            out.economy_system_bytes += bytes;
            *out.system_by_band
                .entry(crate::llm::prompt::band(message))
                .or_default() += bytes;
        } else if message["dial_transient"] == true {
            out.request_tail_bytes += bytes;
        } else {
            out.history_bytes += bytes;
        }
        let content = message["content"].as_str().unwrap_or_default();
        match message["role"].as_str() {
            Some("system" | "developer") => out.system_bytes += bytes,
            Some("tool") => out.tool_result_bytes += bytes,
            Some("user")
                if content.starts_with("[Task focus from dial")
                    || content
                        .trim_start()
                        .starts_with("[Current task evidence packet;") =>
            {
                out.task_context_bytes += bytes
            }
            _ => out.conversation_bytes += bytes,
        }
    }
    out
}

#[cfg(test)]
mod overhead_tests;

impl ContextMeter {
    /// Records the categories of the request just built; they describe the last request only.
    pub fn record_breakdown(&mut self, breakdown: ContextBreakdown) {
        self.breakdown = Some(breakdown);
    }

    pub fn breakdown(&self) -> Option<&ContextBreakdown> {
        self.breakdown.as_ref()
    }

    /// Projects a provider count for a request whose local estimate is `estimate`, calibrated on the
    /// last request the provider measured. Growth adds the estimated difference to that count. When
    /// the provider counted more than estimated and the request has shrunk (compaction, a lean tool
    /// offer), the gap scales with the request: a tokenizer gap measured on a large history must not
    /// be charged in full to the much smaller request that replaces it.
    pub fn predict(&self, estimate: u64) -> u64 {
        if !self.reported || self.request_estimate == 0 {
            return estimate;
        }
        if estimate >= self.request_estimate {
            self.prompt.saturating_add(estimate - self.request_estimate)
        } else if self.prompt > self.request_estimate {
            let scaled =
                u128::from(estimate) * u128::from(self.prompt) / u128::from(self.request_estimate);
            u64::try_from(scaled).unwrap_or(u64::MAX).max(estimate)
        } else {
            self.prompt.saturating_sub(self.request_estimate - estimate)
        }
    }

    /// For budgeting, calibration can raise the local estimate but never lower it.
    pub fn calibrated(&self, estimate: u64) -> u64 {
        self.predict(estimate).max(estimate)
    }

    /// Move the display anchor after a successful compaction without losing the calibration
    /// between the last actual provider count and the serialized request that produced it.
    pub fn rebase(&mut self, estimate: u64, anchor: usize) {
        self.prompt = self.calibrated(estimate);
        self.request_estimate = estimate;
        self.anchor = anchor;
        self.rebased = true;
    }

    pub fn complete(&mut self, estimate: u64, predicted: u64, prompt: Option<u64>, anchor: usize) {
        self.prompt = prompt.unwrap_or(predicted);
        self.request_estimate = estimate;
        self.reported = prompt.is_some();
        self.anchor = anchor;
        self.rebased = false;
    }

    pub fn current(&self, session: &Session) -> (u64, bool) {
        let added = session.weigh_from(self.anchor, evidence::estimate) as u64;
        (
            self.prompt.saturating_add(added),
            !self.reported || self.rebased || session.message_count() > self.anchor,
        )
    }

    pub fn record_prompt(&mut self, tokens: u64, anchor: usize) {
        self.prompt = tokens;
        self.anchor = anchor;
        self.reported = true;
        self.rebased = false;
        // An externally supplied count has no matching serialized request to calibrate.
        self.request_estimate = 0;
    }
}

/// Accumulate bytes across fragments so one-character deltas still advance the meter.
pub(in crate::agent) struct StreamingContext {
    prompt: u64,
    bytes: u64,
    reported_prompt: bool,
    output: Option<u64>,
}
impl StreamingContext {
    pub fn new(prompt: u64) -> Self {
        Self {
            prompt,
            bytes: 0,
            reported_prompt: false,
            output: None,
        }
    }
    pub fn telemetry(&mut self, progress: &crate::llm::ModelProgress) -> (u64, bool) {
        if let Some(prompt) = progress.prompt_tokens {
            self.prompt = prompt;
            self.reported_prompt = true;
        }
        if !progress.estimated
            && let Some(output) = progress.output_tokens
        {
            self.output = Some(output);
        }
        (self.current(), self.estimated())
    }
    fn current(&self) -> u64 {
        self.prompt.saturating_add(
            self.output
                .unwrap_or_else(|| dial_core::text::estimate_tokens_from_bytes(self.bytes)),
        )
    }
    pub fn estimated(&self) -> bool {
        !self.reported_prompt || self.output.is_none()
    }
    pub fn observe(&mut self, text: &str) -> u64 {
        self.bytes = self.bytes.saturating_add(text.len() as u64);
        self.current()
    }
    pub fn finish(&self, prompt: Option<u64>, output: Option<u64>) -> (u64, bool) {
        (
            prompt.unwrap_or(self.prompt).saturating_add(
                output
                    .or(self.output)
                    .unwrap_or_else(|| dial_core::text::estimate_tokens_from_bytes(self.bytes)),
            ),
            (prompt.is_none() && !self.reported_prompt)
                || (output.is_none() && self.output.is_none()),
        )
    }
}

#[cfg(test)]
mod tests;
