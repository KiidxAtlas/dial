//! Observed cost and verdict of agent runs, and the paired significance test over them.

use crate::tools::surface::families::is_file_search;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Metrics {
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub first_useful_ms: Option<u64>,
    #[serde(default)]
    pub repeated_calls: u64,
    #[serde(default)]
    pub tool_errors: u64,
    #[serde(default)]
    pub interventions: u64,
    #[serde(default)]
    pub architecture_tokens: u64,
    #[serde(default)]
    pub verification_failures: u64,
    #[serde(default)]
    pub repair_rounds: u64,
    #[serde(default)]
    pub change_reviews: u64,
    pub generations: u64,
    pub tool_calls: u64,
    pub investigation_calls: u64,
    /// Same-check verdicts after a controller-observed code failure and an outside change.
    #[serde(default)]
    pub check_repair_verdicts: u64,
    /// Of those verdicts, the ones that passed.
    #[serde(default)]
    pub check_repairs_passed: u64,
    pub protocol_errors: u64,
    /// Visible assistant bytes accompanying tool calls, not hidden reasoning or final answers.
    pub chatter_bytes: u64,
    /// Provider-reported output tokens; zero when the provider does not report usage.
    pub completion_tokens: u64,
    /// Reads answered from rows the model already held: pointers, narrowed and changed-lines reads.
    #[serde(default)]
    pub read_reuses: u64,
    /// Source lines those reads did not resend.
    #[serde(default)]
    pub read_lines_reused: u64,
    /// Settled `tool_outcome` operations whose canonical lifecycle state was `cancelled`.
    #[serde(default)]
    pub cancelled_operations: u64,
    /// Settled `tool_outcome` operations whose canonical lifecycle state was `interrupted`.
    #[serde(default)]
    pub interrupted_operations: u64,
}

impl Metrics {
    pub fn observe(&mut self, kind: &str, data: &Value) {
        self.elapsed_ms = self.elapsed_ms.max(data["wall_ms"].as_u64().unwrap_or(0));
        match kind {
            "architecture_synthesis" => {
                self.architecture_tokens = self
                    .architecture_tokens
                    .saturating_add(data["completion_tokens"].as_u64().unwrap_or(0))
            }
            "repair_round" => self.repair_rounds += 1,
            "change_review" => self.change_reviews += 1,
            "verification" if data["passed"] == false => self.verification_failures += 1,
            // Only a changed-revision rerun is a repair verdict. Credit a pass only when a
            // checkpointed edit moved; shell or extension effects alone never count as an edit.
            "check_repair_verdict" if data["change"] != "no_longer_reproduced" => {
                self.check_repair_verdicts += 1;
                if data["verdict"] == "passed"
                    && data["change"] == "checked_after_checkpointed_edits"
                {
                    self.check_repairs_passed += 1;
                }
            }
            "generation" => {
                self.generations += 1;
                self.completion_tokens = self
                    .completion_tokens
                    .saturating_add(data["completion_tokens"].as_u64().unwrap_or(0));
                if data["tool_calls"].as_u64().unwrap_or(0) > 0 {
                    self.chatter_bytes = self.chatter_bytes.saturating_add(
                        data["output"].as_str().map_or(0, |text| text.len() as u64),
                    );
                }
            }
            "tool_call" => {
                self.tool_calls += 1;
                if data["name"].as_str().is_some_and(|name| {
                    matches!(name, "read" | "lsp" | "ast_search") || is_file_search(name)
                }) {
                    self.investigation_calls += 1;
                }
            }
            "tool_result"
                if self.first_useful_ms.is_none()
                    && !matches!(data["name"].as_str(), Some("todo" | "task_list")) =>
            {
                self.first_useful_ms = data["wall_ms"].as_u64();
            }
            "tool_error" => self.tool_errors += 1,
            "investigation_gate" => {
                self.repeated_calls += 1;
                self.interventions += 1;
            }
            // Re-reads answered with a pointer and calls short-circuited by the loop guard.
            "repeated_call" => self.repeated_calls += 1,
            "reasoning_gate" => self.interventions += 1,
            "tool_form_failure" => self.protocol_errors += 1,
            "tool_outcome" => {
                if let Some(state_value) = data.get("operation").and_then(|op| op.get("state"))
                    && let Ok(state) =
                        dial_core::runtime::operation::OperationState::deserialize(state_value)
                {
                    match state {
                        dial_core::runtime::operation::OperationState::Cancelled => {
                            self.cancelled_operations += 1;
                        }
                        dial_core::runtime::operation::OperationState::Interrupted => {
                            self.interrupted_operations += 1;
                        }
                        dial_core::runtime::operation::OperationState::Running
                        | dial_core::runtime::operation::OperationState::Waiting
                        | dial_core::runtime::operation::OperationState::Completed
                        | dial_core::runtime::operation::OperationState::Failed => {}
                    }
                }
            }
            "read_reuse" => {
                self.read_reuses += 1;
                self.read_lines_reused = self
                    .read_lines_reused
                    .saturating_add(data["covered_lines"].as_u64().unwrap_or(0));
            }
            _ => {}
        }
    }

    pub fn add(&mut self, other: &Self) {
        self.elapsed_ms = self.elapsed_ms.saturating_add(other.elapsed_ms);
        self.first_useful_ms = match (self.first_useful_ms, other.first_useful_ms) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (None, b) => b,
            (a, None) => a,
        };
        self.repeated_calls += other.repeated_calls;
        self.tool_errors += other.tool_errors;
        self.interventions += other.interventions;
        self.architecture_tokens = self
            .architecture_tokens
            .saturating_add(other.architecture_tokens);
        self.verification_failures += other.verification_failures;
        self.check_repair_verdicts += other.check_repair_verdicts;
        self.check_repairs_passed += other.check_repairs_passed;
        self.repair_rounds += other.repair_rounds;
        self.change_reviews += other.change_reviews;
        self.generations = self.generations.saturating_add(other.generations);
        self.tool_calls = self.tool_calls.saturating_add(other.tool_calls);
        self.investigation_calls = self
            .investigation_calls
            .saturating_add(other.investigation_calls);
        self.protocol_errors = self.protocol_errors.saturating_add(other.protocol_errors);
        self.chatter_bytes = self.chatter_bytes.saturating_add(other.chatter_bytes);
        self.completion_tokens = self
            .completion_tokens
            .saturating_add(other.completion_tokens);
        self.read_reuses = self.read_reuses.saturating_add(other.read_reuses);
        self.read_lines_reused = self
            .read_lines_reused
            .saturating_add(other.read_lines_reused);
        self.cancelled_operations = self
            .cancelled_operations
            .saturating_add(other.cancelled_operations);
        self.interrupted_operations = self
            .interrupted_operations
            .saturating_add(other.interrupted_operations);
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaseMeasurement {
    pub passed: bool,
    pub metrics: Metrics,
}

/// One sealed case attempt after infrastructure retries. A model-caused failure (thinking loop,
/// rejected tool-call JSON, context overflow) is an unsolved outcome with no observed cost: the
/// metrics of an aborted run are not recoverable, so they are never reported as zeros.
/// Infrastructure failures are not attempts at all; they are retried and then excluded upstream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attempt {
    Measured(CaseMeasurement),
    ModelFailed,
}

impl Attempt {
    pub fn passed(&self) -> bool {
        matches!(self, Attempt::Measured(measurement) if measurement.passed)
    }

    pub fn measurement(&self) -> Option<&CaseMeasurement> {
        match self {
            Attempt::Measured(measurement) => Some(measurement),
            Attempt::ModelFailed => None,
        }
    }
}

/// One-sided exact binomial tail `P(X >= wins)` for `X ~ Binomial(wins + losses, 1/2)`: the chance
/// of at least this many candidate-only wins if candidate and baseline were equally good.
/// Exact integer arithmetic for small samples, log-space summation (no overflow) for large ones.
pub fn sign_test_p(wins: usize, losses: usize) -> f64 {
    if wins == 0 {
        return 1.0;
    }
    let n = wins + losses;
    if n <= 100 {
        let (n, wins) = (n as u128, wins as u128);
        // Binomial coefficients C(n, k) <= 2^100 stay far below u128::MAX in the multiply below.
        let mut c: u128 = 1;
        let mut tail: u128 = 0;
        for k in 0..=n {
            if k >= wins {
                tail += c;
            }
            c = c * (n - k) / (k + 1);
        }
        return tail as f64 / 2f64.powi(n as i32);
    }
    // Sum the smaller tail. Directly summing an almost-one tail accumulates cancellation error
    // and can make p-values spuriously increase as evidence improves.
    if wins <= losses {
        return (1.0 - sign_test_p(losses + 1, wins - 1)).clamp(0.0, 1.0);
    }
    // ln C(n, wins) accumulated as a product of ratios, then walked up the tail term by term.
    let mut ln_term = (1..=wins)
        .map(|i| (((n - wins + i) as f64) / i as f64).ln())
        .sum::<f64>();
    let ln_total = n as f64 * std::f64::consts::LN_2;
    let mut p = 0.0;
    for k in wins..=n {
        p += (ln_term - ln_total).exp();
        if k < n {
            ln_term += ((n - k) as f64).ln() - ((k + 1) as f64).ln();
        }
    }
    p.clamp(0.0, 1.0)
}
