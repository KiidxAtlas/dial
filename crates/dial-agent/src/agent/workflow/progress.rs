//! Request-local display telemetry. Estimated counts never enter billing or conversation history.
use crate::llm::{InferencePhase, ModelProgress, RateSource};
use std::time::Instant;

pub(in crate::agent) struct RequestProgress {
    pub value: ModelProgress,
    bytes: u64,
    exact: bool,
    first: Option<(Instant, u64)>,
}

impl RequestProgress {
    pub fn new() -> Self {
        Self {
            value: ModelProgress::new(InferencePhase::Processing),
            bytes: 0,
            exact: false,
            first: None,
        }
    }

    pub fn observe(&mut self, mut value: ModelProgress, now: Instant) {
        if self.value.phase == InferencePhase::Generating
            && value.phase != InferencePhase::Generating
        {
            return;
        }
        value.normalize();
        self.enter(value.phase);
        if let Some(total) = value.prompt_tokens {
            self.value.prompt_tokens = Some(total);
        }
        if let Some(done) = value.processed_tokens {
            self.value.processed_tokens = Some(done);
        }
        if let Some(cached) = value.cached_tokens {
            self.value.cached_tokens = Some(cached);
        }
        if self.value.phase == InferencePhase::Processing {
            self.value.normalize();
            self.sample(&value, value.processed_tokens, now);
            self.value.eta_secs = value.eta_secs.or_else(|| {
                let total = self.value.prompt_tokens?;
                let done = self.value.processed_tokens?;
                let rate = self.value.tokens_per_second?;
                (done < total).then(|| (total - done) as f64 / rate)
            });
            return;
        }
        if self.value.phase != InferencePhase::Generating {
            return;
        }
        self.value.eta_secs = value.eta_secs;
        let mut sample = None;
        if let Some(tokens) = value
            .output_tokens
            .filter(|_| !(self.exact && value.estimated))
        {
            if !self.exact && !value.estimated {
                self.first = None;
                if self.value.rate_source != Some(RateSource::Native) {
                    self.value.tokens_per_second = None;
                    self.value.rate_source = None;
                }
            }
            // An exact count replaces an estimate, even when it is smaller.
            let count = if self.exact && !value.estimated {
                self.value.output_tokens.unwrap_or(0).max(tokens)
            } else {
                tokens
            };
            if self.value.output_tokens != Some(count) || self.value.estimated != value.estimated {
                sample = Some(count);
            }
            self.value.output_tokens = Some(count);
            self.exact = !value.estimated;
            self.value.estimated = value.estimated;
        }
        self.sample(&value, sample, now);
        self.value.normalize();
    }

    pub fn text(&mut self, text: &str, now: Instant) {
        if text.is_empty() {
            return;
        }
        self.enter(InferencePhase::Generating);
        if !self.exact {
            self.bytes = self.bytes.saturating_add(text.len() as u64);
            let count = dial_core::text::estimate_tokens_from_bytes(self.bytes);
            self.value.output_tokens = Some(count);
            self.value.estimated = true;
            self.rate(count, now);
        }
    }

    // Preserve prompt/cache evidence across phases, never a rate or its sampling window.
    fn enter(&mut self, phase: InferencePhase) {
        if self.value.phase != phase {
            self.value.phase = phase;
            self.value.tokens_per_second = None;
            self.value.rate_source = None;
            self.value.eta_secs = None;
            self.first = None;
        }
    }

    fn sample(&mut self, value: &ModelProgress, count: Option<u64>, now: Instant) {
        if let Some(rate) = value.tokens_per_second {
            if self.value.rate_source != Some(RateSource::Native)
                || value.rate_source == Some(RateSource::Native)
            {
                self.value.tokens_per_second = Some(rate);
                self.value.rate_source = value.rate_source;
            }
        } else if let Some(count) = count {
            self.rate(count, now);
        }
    }

    fn rate(&mut self, tokens: u64, now: Instant) {
        if self.value.rate_source == Some(RateSource::Native) {
            return;
        }
        let (start, first) = *self.first.get_or_insert((now, tokens));
        let seconds = now.saturating_duration_since(start).as_secs_f64();
        if seconds > 0.0 && tokens > first {
            self.value.tokens_per_second = Some((tokens - first) as f64 / seconds);
            self.value.rate_source = Some(if self.value.estimated {
                RateSource::Estimated
            } else {
                RateSource::Observed
            });
        }
    }
}

#[cfg(test)]
mod tests;
