//! User-requested thinking wrap-up: cancel the current generation when the user asks the model to
//! stop deliberating, so the next request acts immediately. Cancellation is request-local: a
//! wrap-up must never look like a user interrupt.
use crate::llm::{self, Chat, Reply, StreamEvent, provider::Backend};
use anyhow::Result;
use parking_lot::Mutex;
use std::{
    fmt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

/// The user wrapped up thinking; the generation was cancelled before any of its tools ran.
#[derive(Debug)]
pub(in crate::agent) struct WrapUp {
    digest: Option<String>,
}
impl WrapUp {
    /// Compact digest of the reasoning before the cutoff, so the next request need not
    /// re-derive the problem from scratch.
    pub(in crate::agent) fn digest(&self) -> Option<&str> {
        self.digest.as_deref()
    }
}
impl fmt::Display for WrapUp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("user requested immediate action (wrapped up thinking)")
    }
}
impl std::error::Error for WrapUp {}

/// Maximum raw bytes kept from the start of a reasoning block for the wrap-up digest.
const PREFIX_CAPTURE_BYTES: usize = 560;
/// Minimum trimmed prefix characters worth preserving in a wrap-up note.
const PREFIX_MIN_CHARS: usize = 80;
/// Target maximum length of the preserved prefix digest.
const PREFIX_MAX_BYTES: usize = 480;

/// The start of the streamed reasoning, kept for the wrap-up digest.
#[derive(Default)]
struct Prefix(String);

impl Prefix {
    fn record(&mut self, text: &str) {
        if self.0.len() >= PREFIX_CAPTURE_BYTES {
            return;
        }
        let budget = PREFIX_CAPTURE_BYTES - self.0.len();
        let mut end = text.len().min(budget);
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        self.0.push_str(&text[..end]);
    }

    /// Compact sentence-bounded digest of the early reasoning.
    fn digest(&self) -> Option<String> {
        let trimmed = self.0.trim();
        if trimmed.chars().count() < PREFIX_MIN_CHARS {
            return None;
        }
        let mut end = trimmed.len().min(PREFIX_MAX_BYTES);
        while end > 0 && !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        let slice = &trimmed[..end];
        let clipped = if end < trimmed.len() {
            slice
                .rfind("\n\n")
                .or_else(|| slice.rfind(". ").map(|i| i + 1))
                .or_else(|| slice.rfind(".\n").map(|i| i + 1))
                .filter(|&i| i >= PREFIX_MIN_CHARS)
                .map(|i| &slice[..i])
                .unwrap_or_else(|| {
                    let word = slice.rfind(char::is_whitespace).unwrap_or(slice.len());
                    &slice[..word]
                })
        } else {
            slice
        };
        let normalized = clipped.split_whitespace().collect::<Vec<_>>().join(" ");
        (normalized.chars().count() >= PREFIX_MIN_CHARS).then_some(normalized)
    }
}

/// Streamed callbacks for one chat call.
pub(in crate::agent) struct Sinks<'a> {
    pub on_text: &'a mut dyn FnMut(&str) -> bool,
    pub on_notice: &'a mut dyn FnMut(&str),
    pub on_event: &'a mut dyn FnMut(&StreamEvent) -> bool,
}

pub(in crate::agent) struct Signals {
    pub interrupt: Arc<AtomicBool>,
    pub wrap_up: Arc<AtomicBool>,
}

/// Runs one chat call that the user can wrap up. A watcher also handles user cancellation when no
/// stream callbacks arrive. A wrap-up returns [`WrapUp`]; no tool from the cancelled reply runs.
pub(in crate::agent) fn chat_with_wrap_up(
    backend: &mut Backend,
    adapter: Option<&Path>,
    request: &Chat,
    timeout: u64,
    signals: Signals,
    sinks: Sinks<'_>,
) -> Result<Reply> {
    let Signals { interrupt, wrap_up } = signals;
    let Sinks {
        on_text,
        on_notice,
        on_event,
    } = sinks;
    let cancel = Arc::new(AtomicBool::new(false));
    let wrapped = AtomicBool::new(false);
    let prefix = Mutex::new(Prefix::default());
    let (done, wait) = mpsc::channel::<()>();
    let result = thread::scope(|scope| {
        // Own the sender in this scope so unwinding a provider/callback also wakes the watcher.
        let done = done;
        let (watch_interrupt, watch_wrap_up, watch_wrapped, watch_cancel) =
            (&interrupt, &wrap_up, &wrapped, &cancel);
        let watcher = scope.spawn(move || {
            loop {
                match wait.recv_timeout(Duration::from_millis(20)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if watch_interrupt.load(Ordering::SeqCst) {
                    watch_cancel.store(true, Ordering::SeqCst);
                    break;
                }
                if watch_wrap_up.swap(false, Ordering::SeqCst) {
                    watch_wrapped.store(true, Ordering::SeqCst);
                    watch_cancel.store(true, Ordering::SeqCst);
                    break;
                }
            }
        });
        let open = || !cancel.load(Ordering::SeqCst) && !interrupt.load(Ordering::SeqCst);
        let mut text = |text: &str| open() && on_text(text);
        let mut event = |event: &StreamEvent| {
            match event {
                StreamEvent::Retry { .. } => *prefix.lock() = Prefix::default(),
                StreamEvent::Reasoning(text) => prefix.lock().record(text),
                _ => {}
            }
            open() && on_event(event)
        };
        let result = backend.chat_with_control_events(
            adapter,
            request,
            crate::llm::Limits {
                timeout_secs: timeout,
                interrupt: cancel.clone(),
            },
            Some(&mut text),
            on_notice,
            &mut event,
        );
        let _ = done.send(());
        let _ = watcher.join();
        result
    });
    if interrupt.load(Ordering::SeqCst) {
        return Err(llm::Interrupted.into());
    }
    if wrapped.load(Ordering::SeqCst) {
        return Err(WrapUp {
            digest: prefix.lock().digest(),
        }
        .into());
    }
    result
}

#[cfg(test)]
mod tests;
