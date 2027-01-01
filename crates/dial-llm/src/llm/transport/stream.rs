//! Server-sent-event reading and chat-completion chunk accumulation.
//!
//! [`read_events`] turns a byte stream into `data:` payloads under hard bounds
//! (total bytes, bytes per line, silence between reads). [`Accumulator`] folds
//! `chat.completion.chunk` payloads into a [`Reply`].
//!
//! The parser checks patience between reads; an arbitrary `Read` can still block forever inside
//! `read`. Production network readers must come from the cancellation-aware transport, which
//! polls below TLS and enforces the same patience clock. Parser byte limits alone are not a
//! cancellation or wall-clock guarantee.

use super::cancel::Patience;
use super::errors::{self, Classified};
use super::{Interrupted, Reply, excerpt, parse_tool_calls};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read};
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

/// Longest accepted SSE line. One chunk carries at most one tool call's
/// arguments (`mlx_lm.server` sends each call whole), so this bounds those.
pub(in crate::llm) const MAX_LINE_BYTES: usize = 1024 * 1024;
/// Most distinct tool calls accepted in one reply.
const MAX_TOOL_CALLS: usize = 128;
/// Drain optional usage/[DONE] briefly without letting a completed reply stall.
const POST_FINISH_GRACE: Duration = Duration::from_millis(2500);

/// A connection closed, stalled, or failed transiently before a complete reply.
/// Partial calls stay inside the failed accumulator and can never be executed.
#[derive(Debug)]
pub(in crate::llm) struct IncompleteStream(pub &'static str);

impl std::fmt::Display for IncompleteStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for IncompleteStream {}

/// Chat-completions servers report truncation and aborted generations with their own finish
/// reasons. Truncation maps onto `length`, which the agent recovers from by raising the output
/// budget; an abort is an incomplete stream (retried), so neither is accepted as a complete answer.
pub(in crate::llm) fn normalized_finish_reason(reason: &str) -> Result<String> {
    match reason {
        "max_tokens" | "model_length" | "model_context_window_exceeded" | "max_output_tokens" => {
            Ok("length".into())
        }
        "error" | "network_error" | "abort" | "aborted" => Err(IncompleteStream(
            "the server ended the generation with an error finish reason before it completed",
        )
        .into()),
        other => Ok(other.into()),
    }
}
/// Chat Completions can send a dedicated refusal field followed by an ordinary `stop`.
pub(in crate::llm) fn chat_finish_reason(reason: Option<&str>, refused: bool) -> Result<String> {
    let reason = normalized_finish_reason(reason.unwrap_or_default())?;
    Ok(if refused { "refusal".into() } else { reason })
}

/// Providers choose whether an idle timeout is safe to retry.
#[derive(Debug)]
pub(in crate::llm) struct StalledStream;

impl std::fmt::Display for StalledStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "chat stream was silent until the idle limit; the server may be stuck or overloaded",
        )
    }
}

impl std::error::Error for StalledStream {}

/// The I/O kind of a read failure, looking through ureq's wrapping. A connection lost inside a
/// compressed body arrives as `Other` around `Decompress("gzip", <the real error>)`, which would
/// otherwise fail the turn instead of reconnecting like any other dropped stream. Corrupt data
/// keeps its own kind (`InvalidData`/`InvalidInput`) and stays non-retryable.
pub(in crate::llm) fn disconnect_kind(error: &std::io::Error) -> ErrorKind {
    let mut current = error;
    for _ in 0..4 {
        if current.kind() != ErrorKind::Other {
            break;
        }
        let Some(inner) = current.get_ref() else {
            break;
        };
        current = if let Some(io) = inner.downcast_ref::<std::io::Error>() {
            io
        } else if let Some(ureq::Error::Decompress(_, io) | ureq::Error::Io(io)) =
            inner.downcast_ref::<ureq::Error>()
        {
            io
        } else {
            break;
        };
    }
    current.kind()
}

/// Classify a failed read of a framed (non-SSE) reply body the way [`read_events_with_progress`] does:
/// silence past the idle limit is a [`StalledStream`], a dropped connection an [`IncompleteStream`], and
/// anything else a redacted response error. Both typed errors classify as transient, so retry applies.
pub(in crate::llm) fn frame_read_error(
    error: std::io::Error,
    patience: &Patience,
    auth: Option<&str>,
) -> anyhow::Error {
    if patience
        .remaining()
        .is_some_and(|remaining| remaining.is_zero())
        || error.kind() == ErrorKind::TimedOut
        || error.to_string().to_ascii_lowercase().contains("timeout")
    {
        return StalledStream.into();
    }
    if matches!(
        disconnect_kind(&error),
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
    ) {
        return IncompleteStream(
            "reading chat stream: connection disconnected before the model finished",
        )
        .into();
    }
    super::response_error(error.into(), auth)
}

/// Read SSE from `reader`, handing every `data:` payload to `on_data`, until it
/// returns `Ok(true)` (stream finished) or the reader reaches EOF. Comments,
/// keep-alives and other fields (`event:`, `id:`, `retry:`) are skipped. Multiple
/// `data:` lines in one event are joined with newlines, per the SSE protocol.
///
/// Time is bounded by silence, never by the length of the reply: the clock restarts on every `data:` event and
/// only on those, so keep-alive comments or a trickle of bytes that never completes an event cannot hold the
/// connection open, while a long answer that keeps producing events can take as long as it needs.
#[cfg(test)]
pub(in crate::llm) fn read_events(
    reader: impl Read,
    total_limit: usize,
    line_limit: usize,
    patience: Patience,
    on_data: impl FnMut(&str) -> Result<bool>,
) -> Result<()> {
    read_events_with_progress(reader, total_limit, line_limit, patience, |_| true, on_data)
}

/// Like read_events, but protocol heartbeats need not reset the idle clock.
pub(in crate::llm) fn read_events_with_progress(
    reader: impl Read,
    total_limit: usize,
    line_limit: usize,
    patience: Patience,
    mut is_progress: impl FnMut(&str) -> bool,
    mut on_data: impl FnMut(&str) -> Result<bool>,
) -> Result<()> {
    read_events_impl(
        reader,
        total_limit,
        line_limit,
        patience,
        false,
        |data, _| is_progress(data),
        |data, _| on_data(data),
    )
}

/// Preserve SSE event names for protocols whose JSON payload may omit its type discriminator.
pub(in crate::llm) fn read_named_events_with_progress(
    reader: impl Read,
    total_limit: usize,
    line_limit: usize,
    patience: Patience,
    is_progress: impl FnMut(&str, Option<&str>) -> bool,
    on_data: impl FnMut(&str, Option<&str>) -> Result<bool>,
) -> Result<()> {
    read_events_impl(
        reader,
        total_limit,
        line_limit,
        patience,
        true,
        is_progress,
        on_data,
    )
}

fn read_events_impl(
    mut reader: impl Read,
    total_limit: usize,
    line_limit: usize,
    patience: Patience,
    capture_names: bool,
    mut is_progress: impl FnMut(&str, Option<&str>) -> bool,
    mut on_data: impl FnMut(&str, Option<&str>) -> Result<bool>,
) -> Result<()> {
    let mut chunk = [0u8; 8192];
    let mut line: Vec<u8> = Vec::new();
    let mut pending = String::new();
    let mut event_name = String::new();
    let mut total = 0usize;
    let mut after_cr = false;
    let mut on_data = |data: &str, name: Option<&str>| {
        if is_progress(data, name) {
            patience.mark_event();
        }
        on_data(data, name)
    };
    let stalled = || {
        patience
            .remaining()
            .is_some_and(|remaining| remaining.is_zero())
    };
    let stall_error = || StalledStream;
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => {
                if stalled()
                    || error.kind() == ErrorKind::TimedOut
                    || error.to_string().to_ascii_lowercase().contains("timeout")
                {
                    return Err(stall_error().into());
                }
                if matches!(
                    disconnect_kind(&error),
                    ErrorKind::UnexpectedEof
                        | ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::BrokenPipe
                ) {
                    return Err(IncompleteStream(
                        "reading chat stream: connection disconnected before the model finished",
                    )
                    .into());
                }
                return Err(error).context("reading chat stream");
            }
        };
        total += count;
        ensure!(
            total <= total_limit,
            "chat stream exceeds {total_limit} bytes"
        );
        for &byte in &chunk[..count] {
            // SSE accepts CR, LF and CRLF, including CRLF split across reads.
            if byte == b'\n' && after_cr {
                after_cr = false;
                continue;
            }
            after_cr = byte == b'\r';
            if byte != b'\n' && byte != b'\r' {
                line.push(byte);
                ensure!(
                    line.len() <= line_limit,
                    "chat stream line exceeds {line_limit} bytes"
                );
            } else {
                let done = dispatch_named(
                    &line,
                    &mut pending,
                    &mut event_name,
                    capture_names,
                    &mut on_data,
                )?;
                line.clear();
                if done {
                    finish_body(&mut reader, &patience);
                    return Ok(());
                }
            }
        }
        // Checked after the bytes were processed so a final chunk that
        // finishes the stream is never discarded for arriving late.
        if stalled() {
            return Err(stall_error().into());
        }
    }
    if !line.is_empty() {
        dispatch_named(
            &line,
            &mut pending,
            &mut event_name,
            capture_names,
            &mut on_data,
        )?;
    }
    if !pending.is_empty() {
        on_data(
            &pending,
            (!event_name.is_empty()).then_some(event_name.as_str()),
        )?;
    }
    Ok(())
}

/// Most bytes read past a finished reply to reach the end of its body.
const TRAILER_BYTES: usize = 64 << 10;
/// Longest wait for the end of a body after its reply finished.
const TRAILER_GRACE: Duration = Duration::from_millis(250);

/// Read what follows a finished reply (a chunked body's terminator, usually already buffered) so
/// the connection ends cleanly and the next request can reuse it. Bounded in bytes and time, and
/// best effort: the reply is complete either way, and a connection not read to its end is simply
/// not reused. The terminal deadline also caps a blocking read in the transport.
fn finish_body(reader: &mut impl Read, patience: &Patience) {
    patience.finish_within(TRAILER_GRACE);
    let started = std::time::Instant::now();
    let mut chunk = [0u8; 4096];
    let mut read = 0;
    while read < TRAILER_BYTES && started.elapsed() < TRAILER_GRACE {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(count) => read += count,
        }
    }
}

fn dispatch_named(
    line: &[u8],
    pending: &mut String,
    name: &mut String,
    capture_names: bool,
    on_data: &mut impl FnMut(&str, Option<&str>) -> Result<bool>,
) -> Result<bool> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if let Some(value) = line.strip_prefix(b"event:") {
        if capture_names {
            let value = value.strip_prefix(b" ").unwrap_or(value);
            name.clear();
            name.push_str(
                std::str::from_utf8(value).context("chat stream event name is not valid UTF-8")?,
            );
        }
        return Ok(false);
    }
    let done = dispatch(line, pending, &mut |data| {
        on_data(data, (!name.is_empty()).then_some(name.as_str()))
    })?;
    if line.is_empty() {
        name.clear();
    }
    Ok(done)
}

fn dispatch(
    line: &[u8],
    pending: &mut String,
    on_data: &mut impl FnMut(&str) -> Result<bool>,
) -> Result<bool> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.is_empty() {
        if pending.is_empty() {
            return Ok(false);
        }
        let done = on_data(pending)?;
        pending.clear();
        return Ok(done);
    }
    let Some(rest) = line.strip_prefix(b"data:") else {
        return Ok(false);
    };
    let rest = rest.strip_prefix(b" ").unwrap_or(rest);
    let payload = std::str::from_utf8(rest).context("chat stream event is not valid UTF-8")?;
    if !pending.is_empty() {
        pending.push('\n');
    }
    pending.push_str(payload);
    Ok(false)
}

/// Prompt tokens served from the provider's cache. OpenAI reports
/// `prompt_tokens_details.cached_tokens`, DeepSeek `prompt_cache_hit_tokens`, and Moonshot/Kimi a
/// top-level `cached_tokens`; the first positive count wins, else the first reported zero.
pub(in crate::llm) fn cached_prompt_tokens(usage: &Value) -> Option<u64> {
    let reported = [
        usage.pointer("/prompt_tokens_details/cached_tokens"),
        usage.get("prompt_cache_hit_tokens"),
        usage.get("cached_tokens"),
    ]
    .map(|value| value.and_then(Value::as_u64));
    let mut counts = reported.into_iter().flatten();
    let first = counts.clone().next();
    counts.find(|count| *count > 0).or(first)
}

/// Fold streamed OpenRouter `reasoning_details` chunks into whole blocks. A chunk continues the
/// block with the same `index` and `type`: its text, summary and data append in order, and its
/// other non-null fields (signature, id, format) are taken as they arrive.
fn merge_reasoning_details(blocks: &mut Vec<Value>, chunks: &[Value]) {
    for chunk in chunks.iter().filter(|chunk| chunk.is_object()) {
        let index = chunk.get("index").and_then(Value::as_u64);
        let block = index.and_then(|index| {
            blocks.iter_mut().find(|block| {
                block.get("index").and_then(Value::as_u64) == Some(index)
                    && block.get("type") == chunk.get("type")
            })
        });
        let Some(Value::Object(block)) = block else {
            blocks.push(chunk.clone());
            continue;
        };
        for (key, value) in chunk.as_object().into_iter().flatten() {
            if value.is_null() {
                continue;
            }
            if let ("text" | "summary" | "data", Some(piece)) = (key.as_str(), value.as_str())
                && let Some(Value::String(text)) = block.get_mut(key)
            {
                text.push_str(piece);
                continue;
            }
            block.insert(key.clone(), value.clone());
        }
    }
}

/// The whole `reasoning_details` blocks of one non-streamed message.
pub(in crate::llm) fn merged_reasoning_details(message: &Value) -> Vec<Value> {
    let mut blocks = Vec::new();
    if let Some(chunks) = message.get("reasoning_details").and_then(Value::as_array) {
        merge_reasoning_details(&mut blocks, chunks);
    }
    blocks
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
    /// The server sent arguments of a type that cannot be a call's arguments. They must not be
    /// dropped: the call would then run as if it had none.
    malformed: bool,
}

#[derive(Default)]
pub(in crate::llm) struct Accumulator {
    text: String,
    refused: bool,
    calls: BTreeMap<u64, PartialCall>,
    /// Server `index` values that a different call id reused, mapped to the slot that call got.
    reused_indexes: BTreeMap<u64, u64>,
    finish_reason: Option<String>,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    done: bool,
    reasoning: String,
    reasoning_tokens: Option<u64>,
    cached_prompt_tokens: Option<u64>,
    reasoning_details: Vec<Value>,
    patience: Option<Patience>,
    /// The request asked for reasoning, so a role-only preamble starts a silent reasoning phase.
    expects_reasoning: bool,
    report_first_response: bool,
    prefill_tps: Option<f64>,
    decode_tps: Option<f64>,
    timing_cache_n: Option<u64>,
}

impl Accumulator {
    pub(in crate::llm) fn with_patience(patience: Patience) -> Self {
        Self {
            patience: Some(patience),
            ..Self::default()
        }
    }

    pub(in crate::llm) fn report_first_response(&mut self) {
        self.report_first_response = true;
    }

    /// The request asked the model to reason: after the server's first chunk, silence is
    /// bounded by the reasoning patience until answer content arrives (see [`Patience::reasoning`]).
    pub(in crate::llm) fn expect_reasoning(&mut self) {
        self.expects_reasoning = true;
    }

    /// Fold one `data:` payload in. Returns true on `[DONE]`. `on_text`
    /// returning false aborts with [`Interrupted`].
    #[cfg(test)]
    pub(in crate::llm) fn feed(
        &mut self,
        data: &str,
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<bool> {
        self.feed_with_events(data, on_text, &mut |_| true)
    }

    pub(in crate::llm) fn feed_with_events(
        &mut self,
        data: &str,
        on_text: &mut dyn FnMut(&str) -> bool,
        on_event: &mut dyn FnMut(&super::StreamEvent) -> bool,
    ) -> Result<bool> {
        let data = data.trim();
        if data.is_empty() {
            return Ok(false);
        }
        if data == "[DONE]" {
            if !self.is_complete() && !on_event(&super::StreamEvent::ReasoningEnded) {
                return Err(Interrupted.into());
            }
            self.done = true;
            return Ok(true);
        }
        let event: Value =
            serde_json::from_str(data).context("chat stream event is not valid JSON")?;
        // Preserve provider counters before any callback or late error can reject this event.
        if let Some(usage) = event.get("usage").filter(|u| u.is_object()) {
            self.prompt_tokens = usage
                .get("prompt_tokens")
                .and_then(Value::as_u64)
                .or(self.prompt_tokens);
            self.completion_tokens = usage
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .or(self.completion_tokens);
            self.reasoning_tokens = usage
                .pointer("/completion_tokens_details/reasoning_tokens")
                .and_then(Value::as_u64)
                .or(self.reasoning_tokens);
            self.cached_prompt_tokens = cached_prompt_tokens(usage).or(self.cached_prompt_tokens);
            super::usage::capture(super::usage::Snapshot {
                input: self.prompt_tokens,
                output: self.completion_tokens,
                cache_read: self.cached_prompt_tokens,
                reasoning: self.reasoning_tokens,
                ..Default::default()
            });
        }
        if let Some(error) = event.get("error").filter(|e| !e.is_null()) {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string);
            let message = message.unwrap_or_else(|| error.to_string());
            let kinds: Vec<&str> = ["type", "code"]
                .iter()
                .filter_map(|key| error.get(*key)?.as_str())
                .collect();
            let class = errors::classify_stream_error(&kinds, &message);
            return Err(Classified::new(
                class,
                format!(
                    "model server reported a stream error: {}",
                    excerpt(message.as_bytes(), message.len() > 512)
                ),
            )
            .into());
        }
        // A validated local response (including a role-only preamble) establishes that the
        // request reached the server. Empty data and transport keep-alives do not.
        if (event.get("choices").is_some_and(Value::is_array)
            || event.get("dial_progress").is_some_and(Value::is_object)
            || event.get("prompt_progress").is_some_and(Value::is_object))
            && std::mem::take(&mut self.report_first_response)
            && !on_event(&super::StreamEvent::Progress(super::ModelProgress::new(
                super::InferencePhase::Processing,
            )))
        {
            return Err(Interrupted.into());
        }
        let mut progress_seen = false;
        // Reasoning content, or a role-only preamble to a request that asked for reasoning.
        let mut reasoning_seen = false;
        let mut answer_seen = false;
        if let Some(raw) = event.get("dial_progress")
            && let Ok(mut progress) = serde_json::from_value::<super::ModelProgress>(raw.clone())
        {
            progress.normalize();
            progress_seen = true;
            // MLX also emits rates sampled from delivery times. Only native engine
            // measurements belong in the reply's decode diagnostics.
            if progress.phase == super::InferencePhase::Generating
                && progress.rate_source == Some(crate::llm::RateSource::Native)
            {
                self.decode_tps = progress.tokens_per_second.or(self.decode_tps);
            }
            if !on_event(&super::StreamEvent::Progress(progress)) {
                return Err(Interrupted.into());
            }
        }
        // llama.cpp `return_progress`: prompt-processing progress, outside the usage chunk.
        if let Some(pp) = event.get("prompt_progress").filter(|p| p.is_object()) {
            let mut progress = super::ModelProgress::new(super::InferencePhase::Processing);
            progress.processed_tokens = pp.get("processed").and_then(Value::as_u64);
            progress.prompt_tokens = pp.get("total").and_then(Value::as_u64);
            progress.cached_tokens = pp.get("cache").and_then(Value::as_u64);
            progress.normalize();
            progress_seen = true;
            if !on_event(&super::StreamEvent::Progress(progress)) {
                return Err(Interrupted.into());
            }
        }
        // llama.cpp `timings` (final chunk): measured prompt and generation rates, reused prompt tokens.
        if let Some(timings) = event.get("timings").filter(|t| t.is_object()) {
            let rate = |key: &str| {
                timings
                    .get(key)
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite() && *n > 0.0)
            };
            self.prefill_tps = rate("prompt_per_second").or(self.prefill_tps);
            self.decode_tps = rate("predicted_per_second").or(self.decode_tps);
            self.timing_cache_n = timings
                .get("cache_n")
                .and_then(Value::as_u64)
                .or(self.timing_cache_n);
        }
        if event.get("usage").is_some_and(Value::is_object) {
            progress_seen = true;
            if let Some(output_tokens) = self.completion_tokens {
                // Usage can arrive during prefill; zero output must not arm generation watchdogs.
                let phase = if output_tokens == 0 {
                    super::InferencePhase::Processing
                } else {
                    super::InferencePhase::Generating
                };
                let mut progress = super::ModelProgress::new(phase);
                progress.prompt_tokens = self.prompt_tokens;
                progress.output_tokens = Some(output_tokens);
                progress.tokens_per_second = if output_tokens == 0 {
                    self.prefill_tps
                } else {
                    self.decode_tps
                };
                progress.normalize();
                if !on_event(&super::StreamEvent::Progress(progress)) {
                    return Err(Interrupted.into());
                }
            }
        }
        // `choices` is empty in the trailing usage chunk. Only choice 0 is used.
        let Some(choice) = event
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| {
                choices
                    .iter()
                    .find(|c| c.get("index").and_then(Value::as_u64).unwrap_or(0) == 0)
            })
        else {
            if progress_seen {
                self.mark_progress();
            }
            return Ok(false);
        };
        if let Some(delta) = choice.get("delta").or_else(|| choice.get("message")) {
            if let Some(piece) = delta
                .get("reasoning_content")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    delta
                        .get("reasoning")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                })
            {
                progress_seen = true;
                reasoning_seen = true;
                self.reasoning.push_str(piece);
                if !on_event(&super::StreamEvent::Reasoning(piece.to_owned())) {
                    return Err(Interrupted.into());
                }
            }
            if let Some(chunks) = delta
                .get("reasoning_details")
                .and_then(Value::as_array)
                .filter(|chunks| !chunks.is_empty())
            {
                progress_seen = true;
                reasoning_seen = true;
                merge_reasoning_details(&mut self.reasoning_details, chunks);
            }
            match delta.get("content") {
                Some(Value::String(piece)) if !piece.is_empty() => {
                    progress_seen = true;
                    answer_seen = true;
                    self.text.push_str(piece);
                    if !on_text(piece) {
                        return Err(Interrupted.into());
                    }
                }
                Some(Value::String(_) | Value::Null) | None => {}
                Some(_) => bail!("chat stream content delta is not a string"),
            }
            if let Some(piece) = delta["refusal"].as_str().filter(|s| !s.is_empty()) {
                self.refused = true;
                progress_seen = true;
                answer_seen = true;
                self.text.push_str(piece);
                if !on_text(piece) {
                    return Err(Interrupted.into());
                }
            }
            if let Some(calls) = delta.get("tool_calls") {
                match calls {
                    Value::Array(calls) => {
                        progress_seen |= !calls.is_empty();
                        answer_seen |= !calls.is_empty();
                        for call in calls {
                            let (index, slot) = self.add_tool_delta(call)?;
                            let args = call.pointer("/function/arguments");
                            let piece = match args {
                                Some(Value::String(piece)) => Some(piece.as_str()),
                                Some(Value::Object(_)) => Some(slot.arguments.as_str()),
                                // Some servers announce the name, omitting arguments until later.
                                None | Some(Value::Null)
                                    if call
                                        .pointer("/function/name")
                                        .and_then(Value::as_str)
                                        .is_some_and(|s| !s.is_empty()) =>
                                {
                                    Some("")
                                }
                                _ => None,
                            };
                            if let Some(piece) = piece
                                && !on_event(&super::StreamEvent::ToolArguments {
                                    index,
                                    id: slot.id.clone(),
                                    name: slot.name.clone(),
                                    delta: piece.to_owned(),
                                })
                            {
                                return Err(Interrupted.into());
                            }
                        }
                    }
                    Value::Null => {}
                    _ => bail!("chat stream tool_calls is not an array"),
                }
            }
        }
        if let Some(reason) = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .filter(|reason| !reason.is_empty())
        {
            // The reply is committed; waiting for optional usage is not reasoning.
            if !self.is_complete() && !on_event(&super::StreamEvent::ReasoningEnded) {
                return Err(Interrupted.into());
            }
            self.finish_reason = Some(reason.to_string());
            progress_seen = true;
            if let Some(patience) = &self.patience {
                patience.finish_within(POST_FINISH_GRACE);
            }
        }
        // The server's first chunk accepted a reasoning request; models such as OpenAI's o-series
        // and gpt-5 then stream nothing until their hidden reasoning ends.
        reasoning_seen |= self.expects_reasoning && !progress_seen && self.patience_unseen();
        match &self.patience {
            Some(patience) if reasoning_seen && !answer_seen => patience.reasoning(),
            Some(patience) if progress_seen => {
                if answer_seen {
                    patience.answering();
                }
                patience.mark_event();
            }
            _ => {}
        }
        Ok(false)
    }

    fn mark_progress(&self) {
        if let Some(patience) = &self.patience {
            patience.mark_event();
        }
    }

    fn patience_unseen(&self) -> bool {
        self.patience
            .as_ref()
            .is_some_and(|patience| !patience.first_event_seen())
    }

    /// Calls are keyed by `index`. A delta without one continues the call with
    /// the same `id`, else the most recent call, else starts a new one. A delta whose `index`
    /// names a call with a different `id` starts a new call.
    fn slot(&mut self, delta: &Value) -> Result<(u64, &mut PartialCall)> {
        let id = delta
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        let key = match delta.get("index").and_then(Value::as_u64) {
            Some(index) => {
                let key = self.reused_indexes.get(&index).copied().unwrap_or(index);
                // A different, non-empty id at an index already in use is a new call (some
                // servers restart indexes per batch); merging would concatenate both calls.
                match (id, self.calls.get(&key)) {
                    (Some(id), Some(call)) if !call.id.is_empty() && call.id != id => {
                        let fresh = self
                            .calls
                            .keys()
                            .next_back()
                            .copied()
                            .unwrap_or(0)
                            .max(key)
                            .checked_add(1)
                            .context("chat stream tool call index overflows")?;
                        self.reused_indexes.insert(index, fresh);
                        fresh
                    }
                    _ => key,
                }
            }
            None => {
                let found = id
                    .and_then(|id| {
                        self.calls
                            .iter()
                            .find(|(_, call)| call.id == id)
                            .map(|(key, _)| *key)
                    })
                    .or_else(|| {
                        if id.is_none() {
                            self.calls.keys().next_back().copied()
                        } else {
                            None
                        }
                    });
                match found {
                    Some(key) => key,
                    None => match self.calls.keys().next_back() {
                        Some(last) => last
                            .checked_add(1)
                            .context("chat stream tool call index overflows")?,
                        None => 0,
                    },
                }
            }
        };
        ensure!(
            self.calls.contains_key(&key) || self.calls.len() < MAX_TOOL_CALLS,
            "chat stream carries more than {MAX_TOOL_CALLS} tool calls"
        );
        Ok((key, self.calls.entry(key).or_default()))
    }

    fn add_tool_delta(&mut self, delta: &Value) -> Result<(u64, &mut PartialCall)> {
        ensure!(
            delta.is_object(),
            "chat stream tool call delta is not an object"
        );
        let (index, slot) = self.slot(delta)?;
        if let Some(id) = delta.get("id").and_then(Value::as_str)
            && slot.id.is_empty()
        {
            slot.id = id.to_string();
        }
        let Some(function) = delta.get("function") else {
            return Ok((index, slot));
        };
        if let Some(name) = function.get("name").and_then(Value::as_str) {
            // Names normally arrive once; tolerate pieces, ignore exact repeats.
            if slot.name.is_empty() {
                slot.name = name.to_string();
            } else if slot.name != name {
                slot.name.push_str(name);
            }
        }
        match function.get("arguments") {
            Some(Value::String(piece)) => slot.arguments.push_str(piece),
            // Some servers send an already-parsed object in one piece.
            Some(object @ Value::Object(_)) if slot.arguments.is_empty() => {
                slot.arguments = object.to_string()
            }
            None | Some(Value::Null) => {}
            // A repeat of the arguments already received adds nothing; anything else conflicts.
            Some(other) => {
                slot.malformed |= !other.is_object()
                    || serde_json::from_str::<Value>(&slot.arguments).ok().as_ref() != Some(other);
            }
        }
        Ok((index, slot))
    }

    /// The finished reply. A stream that ended without a `finish_reason` or
    /// `[DONE]` was cut off; its partial text is not returned.
    pub(in crate::llm) fn is_complete(&self) -> bool {
        self.finish_reason.is_some() || self.done
    }

    pub(in crate::llm) fn finish(self) -> Result<Reply> {
        if !self.is_complete() {
            return Err(IncompleteStream(
                "chat stream ended before the model finished (connection closed early)",
            )
            .into());
        }
        let finish_reason = chat_finish_reason(self.finish_reason.as_deref(), self.refused)?;
        let calls: Vec<Value> = self
            .calls
            .into_values()
            .map(|call| {
                let mut function = Map::new();
                function.insert("name".into(), Value::String(call.name));
                // A non-object is what `parse_tool_calls` reports as malformed.
                let arguments = if call.malformed {
                    Value::Bool(false)
                } else {
                    Value::String(call.arguments)
                };
                function.insert("arguments".into(), arguments);
                json!({ "id": call.id, "type": "function", "function": Value::Object(function) })
            })
            .collect();
        Ok(Reply {
            text: self.text,
            tool_calls: if matches!(finish_reason.as_str(), "refusal" | "content_filter") {
                Vec::new()
            } else {
                parse_tool_calls(&calls)?
            },
            finish_reason,
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            reasoning: self.reasoning,
            reasoning_tokens: self.reasoning_tokens,
            cached_prompt_tokens: self.cached_prompt_tokens.or(self.timing_cache_n),
            prefill_tokens_per_second: self.prefill_tps,
            decode_tokens_per_second: self.decode_tps,
            reasoning_details: super::ReasoningDetails {
                details: self.reasoning_details,
                ..Default::default()
            },
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests;
