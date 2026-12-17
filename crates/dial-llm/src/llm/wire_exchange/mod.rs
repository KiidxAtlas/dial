//! Shared wire exchange driver (`WireCodec` + `run_exchange`).
//!
//! Unifies the repeated `send -> HTTP status check -> error body classification ->
//! stream frame decode -> finish` lifecycle shared by Chat Completions, Anthropic Messages,
//! Gemini, Ollama, Responses, and Bedrock wire implementations.

use crate::llm::{Interrupted, Reply, StreamEvent};
use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};

/// One decoded frame from a provider wire stream.
#[derive(Debug)]
pub enum FrameOutcome {
    /// Continue reading frames.
    Continue,
    /// Stop reading early because the caller's callback returned `false` (cancelled).
    Stop,
    /// The stream reached its terminal end-of-message sentinel.
    Done,
}

/// Protocol-specific codec plugged into [`run_exchange`].
pub trait WireCodec {
    /// Wire-level response reader / frame iterator returned by [`Self::send`].
    type Stream;
    /// Incremental reply accumulator for this wire protocol.
    type State;

    /// Dispatch the HTTP request and return either a live stream or an HTTP status error.
    fn send(&mut self) -> Result<Self::Stream>;

    /// Initialize a fresh accumulator state for the incoming stream.
    fn init_state(&self) -> Self::State;

    /// Read and apply the next frame from `stream` into `state`, forwarding text/events
    /// to callbacks. Return `FrameOutcome::Done` on EOF or protocol sentinel.
    fn next_frame(
        &mut self,
        stream: &mut Self::Stream,
        state: &mut Self::State,
        on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
        on_event: &mut dyn FnMut(&StreamEvent) -> bool,
    ) -> Result<FrameOutcome>;

    /// Finalize the accumulated state into a canonical [`Reply`].
    fn finish(self, state: Self::State) -> Result<Reply>;
}

/// Execute one model wire exchange using `codec`, checking `interrupt` between frames and
/// converting cancellation into [`Interrupted`].
pub fn run_exchange<C: WireCodec>(
    mut codec: C,
    interrupt: &AtomicBool,
    on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    if interrupt.load(Ordering::SeqCst) {
        return Err(Interrupted.into());
    }
    let mut stream = codec.send()?;
    let mut state = codec.init_state();
    loop {
        if interrupt.load(Ordering::SeqCst) {
            return Err(Interrupted.into());
        }
        match codec.next_frame(&mut stream, &mut state, on_text, on_event)? {
            FrameOutcome::Continue => {}
            FrameOutcome::Stop => return Err(Interrupted.into()),
            FrameOutcome::Done => break,
        }
    }
    if interrupt.load(Ordering::SeqCst) {
        return Err(Interrupted.into());
    }
    codec.finish(state)
}

#[cfg(test)]
mod tests;
