//! Streaming model requests with UI heartbeats, stream guards and request recovery.

use crate::agent::*;

mod delivery;
pub(in crate::agent) mod edit_preview;

pub(in crate::agent) enum ChatEvent {
    Retry {
        waiting: bool,
    },
    Progress(llm::ModelProgress),
    WaitingForResponse,
    Activity,
    ReasoningEnded,
    HiddenText(String),
    Text(String),
    Reasoning(String),
    ToolArguments {
        index: u64,
        id: String,
        name: String,
        delta: String,
    },
    ToolCallComplete {
        index: u64,
        id: String,
        name: String,
        arguments: String,
    },
    Notice(String),
    /// A tool the provider's own harness ran; shown as an ordinary (display-only) tool row.
    ProviderTool(Box<llm::ProviderTool>),
    Finished(Box<Result<llm::Reply>>),
}

/// Run blocking work on a scoped thread while the UI keeps painting and taking input (interrupts,
/// steering). The agent itself stays on the UI thread; only the blocking call moves.
pub(in crate::agent) fn blocking_with_heartbeat<T: Send>(
    ui: &mut dyn Ui,
    work: impl FnOnce() -> T + Send,
) -> Result<T> {
    thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(1);
        scope.spawn(move || {
            let _ = tx.send(work());
        });
        receive_with_heartbeat(&rx, ui)
    })
}

/// How often a blocked controller loop hands the UI a heartbeat (input, paint). Loops that wait
/// on workers or background work use it as their longest sleep, so typing stays responsive.
pub(in crate::agent) const HEARTBEAT: Duration = Duration::from_millis(80);

pub(in crate::agent) fn receive_with_heartbeat<T>(rx: &Receiver<T>, ui: &mut dyn Ui) -> Result<T> {
    loop {
        match rx.recv_timeout(HEARTBEAT) {
            Ok(event) => return Ok(event),
            Err(RecvTimeoutError::Timeout) => ui.heartbeat(),
            Err(RecvTimeoutError::Disconnected) => {
                bail!("background operation ended without a result")
            }
        }
    }
}

#[derive(Debug)]
pub(in crate::agent) struct SilentRequest {
    pub(in crate::agent) silence_secs: u64,
    pub(in crate::agent) direction: Option<String>,
    pub(in crate::agent) partial: String,
}
impl std::fmt::Display for SilentRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The model request reported no progress for {}s; the task, conversation and completed tool/file work are kept.",
            self.silence_secs
        )
    }
}
impl std::error::Error for SilentRequest {}

/// Whether observed progress arms a silence clock. Remote first-event deadlines
/// live in the transport; `silence_limit_secs` disables their UI-side clock. A local
/// engine's model load/prefill may be long and silent, so only generation arms its
/// watchdog. Any retry disarms it until generation resumes.
pub(in crate::agent) fn silence_watch_armed(local_model: bool, generating: bool) -> bool {
    !local_model || generating
}

/// The local generation watchdog's limit (`0` disables it). Remote transports own
/// semantic-progress deadlines and bounded retries. A second watchdog must not cancel
/// their request scope at the same deadline, turning a recoverable stall into interruption.
pub(in crate::agent) fn silence_limit_secs(configured_secs: u64, local_model: bool) -> u64 {
    if local_model { configured_secs } else { 0 }
}

/// Whether generation silence has lasted past its limit. Provider backoff is an explicit wait, not
/// a stall: it never arms the watchdog, and the clock restarts when the next attempt begins.
pub(in crate::agent) fn silence_exceeded(
    limit_secs: u64,
    local_model: bool,
    generating: bool,
    backing_off: bool,
    idle: Duration,
) -> bool {
    limit_secs > 0
        && !backing_off
        && silence_watch_armed(local_model, generating)
        && idle.as_secs() >= limit_secs
}

/// Generation-silence bound while a server may be holding back a tool call it is generating.
/// Some local servers (LM Studio) hold every argument byte, and for some models the call's name
/// too, until the call is complete, so writing a large file is silent by design. Mirrors the
/// Anthropic open-call ping patience: generous, but still bounded so a truly stuck server is
/// recovered.
pub(in crate::agent) const BUFFERED_TOOL_ARGUMENTS_PATIENCE_SECS: u64 = 600;

/// The generation-silence limit in force: `limit_secs`, extended while a tool call may be
/// buffered server-side. `0` (disabled) stays disabled; a larger configured limit is kept.
pub(in crate::agent) fn generation_silence_limit(
    limit_secs: u64,
    buffering_tool_call: bool,
) -> u64 {
    if buffering_tool_call && limit_secs > 0 {
        limit_secs.max(BUFFERED_TOOL_ARGUMENTS_PATIENCE_SECS)
    } else {
        limit_secs
    }
}

const LOCAL_STALL_NOTICE: Duration = Duration::from_secs(120);

#[cfg(test)]
thread_local! {
    static TEST_STALL_ELAPSED: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

#[derive(Default)]
struct LocalStallNotice {
    shown: bool,
}

impl LocalStallNotice {
    fn poll(&mut self, silence: Duration) -> Option<String> {
        #[cfg(test)]
        let silence = TEST_STALL_ELAPSED.with(|elapsed| elapsed.get().unwrap_or(silence));
        if silence < LOCAL_STALL_NOTICE || std::mem::replace(&mut self.shown, true) {
            return None;
        }
        Some(format!(
            "The local model server has not responded for {} seconds. You can cancel or keep waiting.",
            silence.as_secs()
        ))
    }
}

/// High-water marks: repeated status/rate reports are not evidence of inference progress.
#[derive(Default)]
struct TelemetryProgress {
    phase: u8,
    processed: u64,
    output: u64,
}

impl TelemetryProgress {
    fn observe(&mut self, value: &llm::ModelProgress) -> bool {
        let phase = match value.phase {
            llm::InferencePhase::Loading => 1,
            llm::InferencePhase::Processing => 2,
            llm::InferencePhase::Generating => 3,
        };
        let processed = value.processed_tokens.unwrap_or(0);
        let output = value.output_tokens.unwrap_or(0);
        let advanced = phase > self.phase || processed > self.processed || output > self.output;
        self.phase = self.phase.max(phase);
        self.processed = self.processed.max(processed);
        self.output = self.output.max(output);
        advanced
    }
}

use crate::agent::behavior::loop_stop::{self, LoopLog, Stopped};
use crate::llm::thinking_loop::{LoopEvidence, LoopKind};

/// Per-call settings for `chat_with_ui`.
#[derive(Clone, Copy)]
pub(in crate::agent) struct ChatOptions<'a> {
    pub(in crate::agent) timeout: u64,
    pub(in crate::agent) render_text: bool,
    pub(in crate::agent) context_tokens: Option<u64>,
    pub(in crate::agent) recovery: Option<&'a crate::config::types::RequestRecoveryConfig>,
}

pub(in crate::agent) struct ChatSinks<'a> {
    pub(in crate::agent) ui: &'a mut dyn Ui,
    pub(in crate::agent) on_idle: &'a mut dyn FnMut(&mut dyn Ui),
}

pub(in crate::agent) struct ChatMonitors<'a, 'm> {
    pub(in crate::agent) previews: Option<&'a edit_preview::Policy>,
    pub(in crate::agent) rules: Option<&'a mut crate::agent::safety::rules::Monitor<'m>>,
    pub(in crate::agent) stream:
        Option<&'a mut dyn crate::agent::run::streaming_dispatch::ToolStream>,
    pub(in crate::agent) wrap_up: Option<Arc<AtomicBool>>,
    pub(in crate::agent) review: Option<&'a mut crate::agent::behavior::session_review::Live<'m>>,
    /// Counts and records replies stopped for repeating themselves. Without it, stops are counted
    /// for this call only and not recorded, and the call fails after `MAX_REQUEST_STOPS`. With it,
    /// the caller is expected to ask again after that error.
    pub(in crate::agent) loops: Option<&'a mut LoopLog>,
}
pub(in crate::agent) fn chat_with_ui(
    backend: &mut Backend,
    adapter: Option<&Path>,
    request: &Chat,
    options: ChatOptions<'_>,
    interrupt: Arc<AtomicBool>,
    ui: &mut dyn Ui,
    on_idle: &mut dyn FnMut(&mut dyn Ui),
) -> Result<llm::Reply> {
    chat_with_ui_inner(
        backend,
        adapter,
        request,
        options,
        interrupt,
        ChatSinks { ui, on_idle },
        None,
    )
}

pub(in crate::agent) fn chat_with_ui_inner(
    backend: &mut Backend,
    adapter: Option<&Path>,
    request: &Chat,
    options: ChatOptions<'_>,
    interrupt: Arc<AtomicBool>,
    sinks: ChatSinks<'_>,
    rules: Option<&mut crate::agent::safety::rules::Monitor<'_>>,
) -> Result<llm::Reply> {
    chat_with_ui_streaming(
        backend,
        adapter,
        request,
        options,
        interrupt,
        sinks,
        ChatMonitors {
            previews: None,
            rules,
            stream: None,
            wrap_up: None,
            review: None,
            loops: None,
        },
    )
}

/// `chat_with_ui_inner` that also reports streamed tool-argument fragments to `stream`.
pub(in crate::agent) fn chat_with_ui_streaming(
    backend: &mut Backend,
    adapter: Option<&Path>,
    request: &Chat,
    options: ChatOptions<'_>,
    interrupt: Arc<AtomicBool>,
    sinks: ChatSinks<'_>,
    monitors: ChatMonitors<'_, '_>,
) -> Result<llm::Reply> {
    let ChatSinks { ui, on_idle } = sinks;
    let ChatMonitors {
        previews,
        mut rules,
        mut stream,
        wrap_up,
        mut review,
        loops,
    } = monitors;
    let caller_continues = loops.is_some();
    let mut unrecorded = LoopLog::default();
    let loops = loops.unwrap_or(&mut unrecorded);
    let mut automatically_retried = false;
    let mut empty_redirect_retried = false;
    let mut redirected: Option<Chat> = None;
    // The previous step's request went in circles: this one is its retry.
    if let Some(redirect) = loops.redirect.take() {
        backend.retry_after_loop();
        redirected = Some(with_redirect(request, &redirect));
    }
    loop {
        let controls = backend.request_controls();
        let result = chat_attempt_with_ui(
            backend,
            adapter,
            redirected.as_ref().unwrap_or(request),
            options,
            interrupt.clone(),
            ChatSinks {
                ui: &mut *ui,
                on_idle: &mut *on_idle,
            },
            ChatMonitors {
                previews,
                rules: rules.as_deref_mut(),
                stream: stream.as_mut().map(|stream| {
                    &mut **stream as &mut dyn crate::agent::run::streaming_dispatch::ToolStream
                }),
                wrap_up: wrap_up.clone(),
                review: review.as_deref_mut(),
                loops: None,
            },
        );
        if result
            .as_ref()
            .err()
            .is_some_and(|error| error.downcast_ref::<SilentRequest>().is_some())
            && !interrupt.load(Ordering::SeqCst)
            && backend.recover_stalled_stream()
        {
            ui.diagnostic("The model's WebSocket made no progress; recovery will use HTTP streaming. Completed tools are not replayed.");
        }
        let mut error = match result {
            Ok(reply) => {
                if redirected.is_some()
                    && !empty_redirect_retried
                    && !interrupt.load(Ordering::SeqCst)
                    && reply.text.trim().is_empty()
                    && reply.tool_calls.is_empty()
                {
                    empty_redirect_retried = true;
                    ui.inference_discarded(
                        "Redirected reply was empty; retrying once for an answer or tool call.",
                    );
                    backend.restore_request_controls(&controls);
                    backend.retry_after_loop();
                    redirected = Some(with_redirect(
                        request,
                        &loop_stop::empty_after_redirect(&request.messages),
                    ));
                    continue;
                }
                let tools: Vec<&str> = reply.tool_calls.iter().map(|c| c.name.as_str()).collect();
                let outcome = if tools.is_empty() {
                    "answer"
                } else {
                    "tool_call"
                };
                if let Err(error) = loops.settle(outcome, &tools) {
                    ui.diagnostic(&format!("The loop record could not be updated: {error:#}"));
                }
                loops.stops = 0;
                return Ok(reply);
            }
            Err(error)
                if error.downcast_ref::<Stopped>().is_some()
                    && !interrupt.load(Ordering::SeqCst) =>
            {
                let stopped = error.downcast_ref::<Stopped>().expect("matched above");
                // A session review restarts from the turn loop, which rebuilds the request.
                let looped = error.downcast_ref::<llm::errors::ThinkingLoop>();
                let retry_here = loops.stops + 1 < loop_stop::MAX_REQUEST_STOPS;
                let retrying = looped.is_none() || retry_here || caller_continues;
                let reason = looped.map_or_else(|| error.root_cause().to_string(), |l| l.0.clone());
                let record = loops
                    .stop(loop_stop::Stop {
                        stopped,
                        reason: &reason,
                        model: backend.model_label(),
                        request: backend.wire_body().unwrap_or_default(),
                        retrying,
                    })
                    .unwrap_or_else(|error| {
                        ui.diagnostic(&format!("The loop record could not be saved: {error:#}"));
                        None
                    });
                let quote = loop_stop::quote(&stopped.evidence);
                let action = if retrying {
                    "Asking for the next step instead"
                } else {
                    "It did this again after each retry, so Dial gave up on this request"
                };
                ui.inference_discarded_event(
                    &crate::agent::ui::ui_event::UiEvent::new(
                        crate::agent::ui::ui_event::EventKind::Recovery,
                        format!("Stopped a reply that was going in circles ({reason}). {action}."),
                    )
                    .with_detail(
                        crate::agent::ui::ui_event::EventDetail::LoopStop {
                            kind: stopped.evidence.kind,
                            repeated: quote,
                            stop: loops.stops,
                            retrying,
                            record: record.map(|path| path.display().to_string()),
                        },
                    ),
                );
                if looped.is_none() || !retrying {
                    return Err(error);
                }
                let redirect = match error
                    .downcast_ref::<crate::agent::safety::stream_guards::GeminiHeaderRunaway>()
                {
                    Some(runaway) => {
                        crate::agent::safety::stream_guards::render_gemini_tool_call_reminder(
                            runaway.count,
                        )
                    }
                    None => loop_stop::redirect(&stopped.evidence, &request.messages, loops.stops),
                };
                if !retry_here {
                    loops.redirect = Some(redirect);
                    return Err(error);
                }
                // Discard the looping attempt and re-sample the same model with a hidden,
                // request-local redirect. It is never journaled.
                backend.restore_request_controls(&controls);
                // Local routes re-sample with the lowest reasoning effort the model offers;
                // only `assistance.local.loop_penalty` adds a presence and repetition penalty.
                backend.retry_after_loop();
                redirected = Some(with_redirect(request, &redirect));
                continue;
            }
            Err(error)
                if error
                    .downcast_ref::<SilentRequest>()
                    .is_some_and(|stall| stall.partial.trim().is_empty())
                    && !interrupt.load(Ordering::SeqCst) =>
            {
                error
            }
            Err(error) => return Err(error),
        };
        if !automatically_retried && options.recovery.is_some_and(|policy| policy.retry_once) {
            automatically_retried = true;
            backend.restore_request_controls(&controls);
            ui.diagnostic("Retrying only the silent inference request once, with the same context. Completed tools are not replayed.");
            continue;
        }
        if options.render_text && ui.interactive_input() {
            let choices = vec![
                "Retry only this request".into(),
                "Pause and keep completed work".into(),
            ];
            if let Some(answer) =
                ui.ask_user("Model request needs recovery", &error.to_string(), &choices)
            {
                if answer == choices[0] {
                    backend.restore_request_controls(&controls);
                    continue;
                }
                if !answer.trim().is_empty() && answer != choices[1] {
                    error.downcast_mut::<SilentRequest>().unwrap().direction = Some(answer);
                }
            }
        }
        return Err(error);
    }
}

/// The request with a hidden notice after its messages.
fn with_redirect(request: &Chat, redirect: &str) -> Chat {
    let mut retry = request.clone();
    retry
        .messages
        .push(json!({"role":"user","content":redirect,"dial_transient":true}));
    retry
}

/// Appends to the kept end of a reply, dropping its start once it is twice the recorded size.
fn keep_reply_end(kept: &mut String, text: &str) {
    kept.push_str(text);
    if kept.len() > 2 * loop_stop::MAX_REPLY_BYTES {
        let cut = kept.ceil_char_boundary(kept.len() - loop_stop::MAX_REPLY_BYTES);
        kept.drain(..cut);
    }
}

pub(in crate::agent) fn chat_attempt_with_ui(
    backend: &mut Backend,
    adapter: Option<&Path>,
    request: &Chat,
    options: ChatOptions<'_>,
    interrupt: Arc<AtomicBool>,
    sinks: ChatSinks<'_>,
    monitors: ChatMonitors<'_, '_>,
) -> Result<llm::Reply> {
    let ChatSinks { ui, on_idle } = sinks;
    let ChatMonitors {
        previews,
        mut rules,
        mut stream,
        wrap_up,
        mut review,
        loops: _,
    } = monitors;
    if let Some(review) = review.as_deref_mut() {
        review.restart(ui);
    }
    if let Some(monitor) = rules.as_deref_mut() {
        monitor.restart();
    }
    if let Some(stream) = stream.as_deref_mut() {
        stream.restart();
    }
    let ChatOptions {
        timeout,
        render_text,
        context_tokens,
        recovery,
    } = options;
    let external_interrupt = interrupt;
    let interrupt = Arc::new(AtomicBool::new(false));
    let cancel_request = interrupt.clone();
    let local_model = backend.local_inference();
    let silence_limit = recovery.map_or(0, |policy| {
        silence_limit_secs(policy.silence_secs, local_model)
    });
    let mut context =
        context_tokens.map(crate::agent::window::context_meter::StreamingContext::new);
    if let Some(tokens) = context_tokens {
        ui.context_usage(tokens, true);
    }
    let (tx, mut rx) = delivery::channel();
    // The provider thread closes the restart window before enqueueing answer/tool output.
    // An atomic claim prevents the UI watchdog from discarding already queued work.
    const OPEN: u8 = 0;
    const CLOSED: u8 = 1;
    const CLAIMED: u8 = 2;
    let restart_state = std::sync::atomic::AtomicU8::new(OPEN);
    let mut progress = local_model.then(crate::agent::workflow::progress::RequestProgress::new);
    ui.provider_retry_control(Some(backend.retry_control()));
    ui.request_started();
    ui.model_wait(Duration::ZERO);
    // Starting the request publishes its body first. If that (or any earlier) publication
    // failed, the reply could never be shown or recorded: stop before contacting the provider
    // instead of racing the worker's send against the cancellation below.
    if let Some(error) = ui.execution_error() {
        ui.provider_retry_control(None);
        ui.request_finished(false);
        return Err(anyhow::Error::msg(error));
    }
    // Model family picks the detectors; `None` means they are off for this route or the kill
    // switch is set.
    let loop_policy = backend
        .loop_guards()
        .then(|| llm::thinking_loop::policy_for(backend.model_label()))
        .flatten();
    let hesitation_pivots = backend.hesitation_pivots();
    let result = thread::scope(|scope| {
        let restart = &restart_state;
        let worker = thread::Builder::new()
            .name("dial-model".to_owned())
            .spawn_scoped(scope, move || {
                let mut on_text = |text: &str| {
                    if !text.is_empty() {
                        let _ = restart.compare_exchange(
                            OPEN,
                            CLOSED,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        );
                    }
                    tx.send(ChatEvent::Text(text.to_owned())).is_ok()
                        && !interrupt.load(Ordering::SeqCst)
                };
                let mut on_notice = |notice: &str| {
                    let _ = tx.send(ChatEvent::Notice(notice.to_owned()));
                };
                let mut on_event = |event: &llm::StreamEvent| {
                    match event {
                        llm::StreamEvent::Retry { .. }
                        | llm::StreamEvent::ReasoningEnded
                        | llm::StreamEvent::HiddenText(_)
                        | llm::StreamEvent::ToolArguments { .. }
                        | llm::StreamEvent::ToolCallComplete { .. } => {
                            let _ = restart.compare_exchange(
                                OPEN,
                                CLOSED,
                                Ordering::SeqCst,
                                Ordering::SeqCst,
                            );
                        }
                        _ => {}
                    }
                    match event {
                        llm::StreamEvent::Retry { waiting } => {
                            let _ = tx.send(ChatEvent::Retry { waiting: *waiting });
                        }
                        llm::StreamEvent::Progress(value) => {
                            let _ = tx.send(ChatEvent::Progress(value.clone()));
                        }
                        llm::StreamEvent::WaitingForResponse => {
                            let _ = tx.send(ChatEvent::WaitingForResponse);
                        }
                        llm::StreamEvent::Activity => {
                            let _ = tx.send(ChatEvent::Activity);
                        }
                        llm::StreamEvent::ReasoningEnded => {
                            let _ = tx.send(ChatEvent::ReasoningEnded);
                        }
                        llm::StreamEvent::ProviderStatus(text) => {
                            let _ = tx.send(ChatEvent::Activity);
                            let _ = tx.send(ChatEvent::Notice(text.trim().to_owned()));
                        }
                        llm::StreamEvent::ProviderTool(tool) => {
                            let _ = tx.send(ChatEvent::Activity);
                            let _ = tx.send(ChatEvent::ProviderTool(Box::new(tool.clone())));
                        }
                        llm::StreamEvent::HiddenText(text) => {
                            let _ = tx.send(ChatEvent::HiddenText(text.clone()));
                        }
                        llm::StreamEvent::Reasoning(text) => {
                            let _ = tx.send(ChatEvent::Reasoning(text.clone()));
                        }
                        llm::StreamEvent::ToolArguments {
                            index,
                            id,
                            name,
                            delta,
                        } => {
                            let _ = tx.send(ChatEvent::ToolArguments {
                                index: *index,
                                id: id.clone(),
                                name: name.clone(),
                                delta: delta.clone(),
                            });
                        }
                        llm::StreamEvent::ToolCallComplete {
                            index,
                            id,
                            name,
                            arguments,
                        } => {
                            let _ = tx.send(ChatEvent::ToolCallComplete {
                                index: *index,
                                id: id.clone(),
                                name: name.clone(),
                                arguments: arguments.clone(),
                            });
                        }
                    }
                    !interrupt.load(Ordering::SeqCst)
                };
                let result = if let Some(wrap_up) = wrap_up.clone() {
                    crate::agent::workflow::reasoning::chat_with_wrap_up(
                        backend,
                        adapter,
                        request,
                        timeout,
                        crate::agent::workflow::reasoning::Signals {
                            interrupt: Arc::clone(&interrupt),
                            wrap_up,
                        },
                        crate::agent::workflow::reasoning::Sinks {
                            on_text: &mut on_text,
                            on_notice: &mut on_notice,
                            on_event: &mut on_event,
                        },
                    )
                } else {
                    backend.chat_with_control_events(
                        adapter,
                        request,
                        crate::llm::Limits {
                            timeout_secs: timeout,
                            interrupt: Arc::clone(&interrupt),
                        },
                        Some(&mut on_text),
                        &mut on_notice,
                        &mut on_event,
                    )
                };
                let _ = restart.compare_exchange(OPEN, CLOSED, Ordering::SeqCst, Ordering::SeqCst);
                let _ = tx.send(ChatEvent::Finished(Box::new(result)));
            })
            .map_err(|error| anyhow::anyhow!("could not start model worker: {error}"))?;
        // Separate tails: reasoning and visible prose must not concatenate into one cycle. Visible
        // text latches the reasoning detector off.
        // Model class picks the detectors; `None` means the kill switch is set.
        let fresh_reasoning_guard = || {
            loop_policy.map(|p| {
                let guard = llm::thinking_loop::ThinkingLoopGuard::new(p.semantic);
                match hesitation_pivots {
                    Some(limit) => guard.with_hesitation_limit(limit),
                    None => guard,
                }
            })
        };
        let fresh_text_guard =
            || loop_policy.map(|p| llm::thinking_loop::ThinkingLoopGuard::new(p.semantic));
        let mut reasoning_loop = fresh_reasoning_guard();
        let mut text_loop = fresh_text_guard();
        let mut header_loop = loop_policy
            .filter(|p| p.header)
            .map(|_| llm::thinking_loop::GeminiHeaderRunDetector::default());
        let mut header_runaway: Option<usize> = None;
        let mut thinking_loop_reason = None;
        let mut loop_evidence: Option<LoopEvidence> = None;
        // The end of this attempt's reasoning and answer text, for the record of a loop.
        let mut streamed_reply = String::new();
        let mut last_tick = Instant::now();
        let mut last_progress = Instant::now();
        let mut generating = false;
        // A tool call is open (its name arrived) and no argument bytes have streamed since.
        let mut buffering_tool_arguments = false;
        // Reasoning or text streamed with tools on offer and no call seen since: silence here may
        // be a call the server has not announced. Ignored once the server reports output tokens,
        // because then a hidden call would still show as advancing counts.
        let mut call_may_be_unannounced = false;
        let mut telemetry = TelemetryProgress::default();
        // True while the provider waits out a retry delay (`Retry { waiting: true }`).
        let mut backing_off = false;
        let mut stalled = None;
        let mut stall_notice = LocalStallNotice::default();
        let mut last_response = last_progress;
        let mut partial_text = String::new();
        // Text, reasoning or argument previews in this attempt; the boundary fallback needs it.
        let mut streamed_output = false;
        // Once any answer or tool output starts, don't discard it for a later reasoning span.
        let mut reasoning_only = true;
        // Provider-run tools (agy) that already have a row; later updates only settle it.
        let mut provider_rows = std::collections::HashSet::new();
        let mut drafts = edit_preview::Drafts::default();
        let result = loop {
            // Cancellation is checked for every delivery, not only the timed heartbeat:
            // fast providers can leave many late text/reasoning/tool events queued.
            if external_interrupt.load(Ordering::SeqCst) {
                cancel_request.store(true, Ordering::SeqCst);
            }
            if cancel_request.load(Ordering::SeqCst) {
                rx.cancel();
                drafts.clear(ui);
            } else if let Some(policy) = previews {
                drafts.poll(scope, policy, &request.tools, &cancel_request, ui);
            }
            if let Some(error) = ui.execution_error() {
                cancel_request.store(true, Ordering::SeqCst);
                break Err(anyhow::Error::msg(error));
            }
            if let Some(monitor) = rules
                .as_deref_mut()
                .filter(|m| m.hit.is_some() || m.failure.is_some())
            {
                cancel_request.store(true, Ordering::SeqCst);
                rx.cancel();
                match rx.recv_timeout(Duration::from_millis(80)) {
                    Ok(ChatEvent::Finished(_)) | Err(RecvTimeoutError::Disconnected) => {
                        if let Some(failure) = &monitor.failure {
                            break Err(anyhow::anyhow!("{failure}"));
                        }
                        break Err(anyhow::Error::new(monitor.hit.clone().unwrap()));
                    }
                    _ => {
                        on_idle(ui);
                        continue;
                    }
                }
            }
            match rx.recv_timeout(Duration::from_millis(80)) {
                Ok(event)
                    if !matches!(event, ChatEvent::Finished(_))
                        && (cancel_request.load(Ordering::SeqCst)
                            || external_interrupt.load(Ordering::SeqCst)) =>
                {
                    cancel_request.store(true, Ordering::SeqCst);
                    rx.cancel();
                    continue;
                }
                Ok(ChatEvent::Finished(_)) if stalled.is_some() => {
                    break Err(anyhow::Error::new(SilentRequest {
                        silence_secs: stalled.unwrap(),
                        direction: None,
                        partial: std::mem::take(&mut partial_text),
                    }));
                }
                Ok(_) if stalled.is_some() => {} // Never expose the cancelled attempt's late partial output.
                Ok(ChatEvent::Retry { waiting }) => {
                    drafts.clear(ui);
                    if let Some(review) = review.as_deref_mut() {
                        review.restart(ui);
                    }
                    ui.request_phase(if waiting {
                        RequestPhase::Backoff
                    } else {
                        RequestPhase::Retrying
                    });
                    last_progress = Instant::now();
                    generating = false;
                    reasoning_only = true;
                    buffering_tool_arguments = false;
                    call_may_be_unannounced = false;
                    telemetry = TelemetryProgress::default();
                    backing_off = waiting;
                    last_response = last_progress;
                    if waiting {
                        let discarded_output = std::mem::take(&mut streamed_output);
                        partial_text.clear();
                        streamed_reply.clear();
                        // StateUi announces the boundary itself, after interrupting the bodies. A raw
                        // surface has no such reducer, so the request loop announces it here.
                        if discarded_output && !ui.owns_attempt_boundary() {
                            ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                                crate::agent::ui::ui_event::EventKind::Retry,
                                "Provider retry: the partial answer from the failed attempt was discarded; the next attempt starts fresh.",
                            ));
                        }
                        if let Some(stream) = stream.as_deref_mut() {
                            stream.restart();
                        }
                        // A discarded attempt's output must not count toward the next one. A loop
                        // already detected keeps its verdict; that attempt is being cancelled.
                        if thinking_loop_reason.is_none() {
                            reasoning_loop = fresh_reasoning_guard();
                            text_loop = fresh_text_guard();
                            if let Some(header) = &mut header_loop {
                                header.reset();
                            }
                        }
                        if let Some(monitor) = rules.as_deref_mut() {
                            monitor.retry();
                        }
                        context = context_tokens
                            .map(crate::agent::window::context_meter::StreamingContext::new);
                        if let Some(tokens) = context_tokens {
                            ui.context_usage(tokens, true);
                        }
                        progress = progress
                            .as_ref()
                            .map(|_| crate::agent::workflow::progress::RequestProgress::new());
                    }
                }
                Ok(ChatEvent::WaitingForResponse) => {
                    ui.request_phase(RequestPhase::Waiting);
                    last_progress = Instant::now();
                }
                Ok(ChatEvent::Progress(value))
                    if generating && value.phase != llm::InferencePhase::Generating => {}
                Ok(ChatEvent::Progress(value)) => {
                    if value.phase != llm::InferencePhase::Loading {
                        last_response = Instant::now();
                    }
                    ui.request_phase(match value.phase {
                        llm::InferencePhase::Loading => RequestPhase::Loading,
                        llm::InferencePhase::Processing => RequestPhase::Processing,
                        llm::InferencePhase::Generating => RequestPhase::Generating,
                    });
                    generating |= value.phase == llm::InferencePhase::Generating;
                    if telemetry.observe(&value) {
                        last_progress = Instant::now();
                    }
                    if let Some(context) = &mut context {
                        let (tokens, estimated) = context.telemetry(&value);
                        ui.context_usage(tokens, estimated);
                    }
                    if let Some(progress) = &mut progress {
                        progress.observe(value, last_progress);
                        ui.model_progress(&progress.value);
                    } else {
                        // Remote providers can report a phase even though we only
                        // estimate token counts and rates for local inference.
                        ui.model_progress(&value);
                    }
                }
                Ok(ChatEvent::Activity) => {
                    last_progress = Instant::now();
                    last_response = last_progress;
                }
                Ok(ChatEvent::ReasoningEnded) => {
                    reasoning_only = false;
                    if let Some(review) = review.as_deref_mut() {
                        review.end_span(ui);
                    }
                    last_progress = Instant::now();
                    last_response = last_progress;
                }
                Ok(ChatEvent::HiddenText(text)) => {
                    reasoning_only = false;
                    if let Some(review) = review.as_deref_mut() {
                        review.end_span(ui);
                    }
                    if !text.is_empty() {
                        ui.request_content();
                        last_progress = Instant::now();
                        // The call itself is streaming, so it is not being held back.
                        call_may_be_unannounced = false;
                        generating = true;
                        ui.request_phase(RequestPhase::Generating);
                        if let Some(progress) = &mut progress {
                            progress.text(&text, last_progress);
                            ui.model_progress(&progress.value);
                        }
                        if render_text && let Some(context) = &mut context {
                            ui.context_usage(context.observe(&text), context.estimated());
                        }
                    }
                }
                Ok(ChatEvent::Text(text) | ChatEvent::Reasoning(text)) if text.is_empty() => {}
                Ok(ChatEvent::Text(text)) => {
                    ui.request_content();
                    reasoning_only = false;
                    if let Some(review) = review.as_deref_mut() {
                        review.end_span(ui);
                    }
                    if rules.as_deref_mut().is_some_and(|m| !m.text(&text, false)) {
                        cancel_request.store(true, Ordering::SeqCst);
                        ui.inference_discarded("Portable guidance intercepted this inference (match or coverage limit); no attempted tools will execute.");
                        continue;
                    }
                    partial_text.push_str(&text);
                    keep_reply_end(&mut streamed_reply, &text);
                    streamed_output |= !text.is_empty();
                    if !text.is_empty() {
                        if let Some(mut guard) = reasoning_loop.take()
                            && thinking_loop_reason.is_none()
                        {
                            // Visible text ends the reasoning phase: flush its tail first.
                            thinking_loop_reason = guard.flush();
                            loop_evidence = guard.take_evidence();
                            if thinking_loop_reason.is_some() {
                                cancel_request.store(true, Ordering::SeqCst);
                            }
                        }
                        if let Some(header) = &mut header_loop {
                            header.reset();
                        }
                    }
                    if thinking_loop_reason.is_none()
                        && let Some(guard) = &mut text_loop
                    {
                        thinking_loop_reason = guard.push(&text);
                        loop_evidence = guard.take_evidence();
                        if thinking_loop_reason.is_some() {
                            cancel_request.store(true, Ordering::SeqCst);
                        }
                    }
                    if cancel_request.load(Ordering::SeqCst) {
                        continue;
                    }
                    if !text.is_empty() {
                        generating = true;
                        call_may_be_unannounced = !request.tools.is_empty();
                        ui.request_phase(RequestPhase::Generating);
                    }
                    last_progress = Instant::now();
                    if let Some(progress) = &mut progress {
                        progress.text(&text, last_progress);
                        ui.model_progress(&progress.value);
                    }
                    if render_text {
                        if let Some(context) = &mut context {
                            ui.context_usage(context.observe(&text), context.estimated());
                        }
                        ui.text_delta(&text);
                    }
                }
                Ok(ChatEvent::Notice(notice)) => {
                    ui.notice(&notice);
                }
                Ok(ChatEvent::ProviderTool(tool)) => {
                    ui.request_content();
                    reasoning_only = false;
                    streamed_output = true;
                    if provider_rows.insert(tool.id.clone()) {
                        ui.tool_call_with_args(
                            &tool.id,
                            &tool.name,
                            &tool.summary,
                            &tool.arguments,
                        );
                    }
                    if let Some(result) = &tool.result {
                        let output = ToolOutput {
                            execution: Default::default(),
                            data: result.data.clone(),
                            text: result.text.clone(),
                            is_error: result.is_error,
                        };
                        ui.tool_result_with_id(&tool.id, &tool.name, &output);
                    }
                }
                Ok(ChatEvent::Reasoning(text)) => {
                    ui.request_content();
                    if rules.as_deref_mut().is_some_and(|m| !m.text(&text, true)) {
                        cancel_request.store(true, Ordering::SeqCst);
                        ui.inference_discarded("Portable guidance intercepted this inference (match or coverage limit); no attempted tools will execute.");
                        continue;
                    }
                    streamed_output = true;
                    keep_reply_end(&mut streamed_reply, &text);
                    if thinking_loop_reason.is_none()
                        && let Some(guard) = &mut reasoning_loop
                    {
                        thinking_loop_reason = guard.push(&text);
                        loop_evidence = guard.take_evidence();
                        if thinking_loop_reason.is_some() {
                            cancel_request.store(true, Ordering::SeqCst);
                        }
                    }
                    if thinking_loop_reason.is_none()
                        && let Some(header) = &mut header_loop
                        && let Some(count) = header.push(&text)
                    {
                        header_runaway = Some(count);
                        cancel_request.store(true, Ordering::SeqCst);
                    }
                    if cancel_request.load(Ordering::SeqCst) {
                        continue;
                    }
                    last_progress = Instant::now();
                    if !text.is_empty() {
                        if let Some(review) = review.as_deref_mut() {
                            review.reasoning(last_progress, &text);
                        }
                        generating = true;
                        call_may_be_unannounced = !request.tools.is_empty();
                        ui.request_phase(RequestPhase::Generating);
                    }
                    if let Some(progress) = &mut progress {
                        progress.text(&text, last_progress);
                        ui.model_progress(&progress.value);
                    }
                    if render_text {
                        if let Some(context) = &mut context {
                            ui.context_usage(context.observe(&text), context.estimated());
                        }
                        ui.reasoning_delta(&text);
                    }
                }
                Ok(ChatEvent::ToolArguments {
                    index,
                    id,
                    name,
                    delta,
                }) => {
                    reasoning_only = false;
                    if let Some(review) = review.as_deref_mut() {
                        review.end_span(ui);
                    }
                    if cancel_request.load(Ordering::SeqCst)
                        || external_interrupt.load(Ordering::SeqCst)
                    {
                        continue;
                    }
                    if !delta.is_empty() {
                        ui.request_content();
                    }
                    if rules
                        .as_deref_mut()
                        .is_some_and(|m| !m.tool(index.try_into().unwrap(), &name, &delta))
                    {
                        cancel_request.store(true, Ordering::SeqCst);
                        ui.inference_discarded("Portable tool guidance intercepted this inference (match or coverage limit); no partial tool call will execute.");
                        continue;
                    }
                    // A tool call starts the tool phase: the text detector stops watching.
                    text_loop = None;
                    if !cancel_request.load(Ordering::SeqCst)
                        && !external_interrupt.load(Ordering::SeqCst)
                        && let Some(stream) = stream.as_deref_mut()
                    {
                        stream.arguments(index, &id, &name, &delta);
                    }
                    if !name.is_empty()
                        && let Some(header) = &mut header_loop
                    {
                        header.reset();
                    }
                    if !delta.is_empty() || (!generating && !name.is_empty()) {
                        last_progress = Instant::now();
                        generating = true;
                        ui.request_phase(RequestPhase::Generating);
                    }
                    call_may_be_unannounced = false;
                    if !delta.is_empty() {
                        buffering_tool_arguments = false;
                    } else if !name.is_empty() {
                        last_progress = Instant::now();
                        buffering_tool_arguments = true;
                    }
                    if let Some(progress) = &mut progress {
                        progress.text(&delta, last_progress);
                        ui.model_progress(&progress.value);
                    }
                    if render_text {
                        streamed_output = true;
                        if let Some(context) = &mut context {
                            ui.context_usage(context.observe(&delta), context.estimated());
                        }
                        ui.tool_arguments_delta(index, &id, &name, &delta);
                        if previews.is_some() {
                            drafts.append(index, &id, &name, &delta, ui);
                        }
                    }
                }
                Ok(ChatEvent::ToolCallComplete {
                    index,
                    id,
                    name,
                    arguments,
                }) => {
                    reasoning_only = false;
                    if let Some(review) = review.as_deref_mut() {
                        review.end_span(ui);
                    }
                    if cancel_request.load(Ordering::SeqCst)
                        || external_interrupt.load(Ordering::SeqCst)
                    {
                        continue;
                    }
                    drafts.close(index, ui);
                    // Completion-only providers must pass the same portable guidance boundary.
                    // Never repair malformed JSON to make a speculative call executable.
                    let Ok(value) = serde_json::from_str::<Value>(&arguments) else {
                        continue;
                    };
                    if !value.is_object() {
                        continue;
                    }
                    ui.request_content();
                    let call = ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments: value,
                        malformed_arguments: false,
                    };
                    if rules.as_deref_mut().is_some_and(|monitor| {
                        !monitor.completed_tool(index.try_into().unwrap(), &call)
                    }) {
                        cancel_request.store(true, Ordering::SeqCst);
                        ui.inference_discarded("Portable tool guidance intercepted this inference (match or coverage limit); no completed tool call will execute.");
                        continue;
                    }
                    if !cancel_request.load(Ordering::SeqCst)
                        && !external_interrupt.load(Ordering::SeqCst)
                        && let Some(stream) = stream.as_deref_mut()
                    {
                        stream.completed(index, &id, &name, &arguments);
                    }
                }
                Ok(ChatEvent::Finished(result)) => {
                    let result = *result;
                    if let (Some(monitor), Ok(reply)) = (rules.as_deref_mut(), &result) {
                        if let Some(hit) = monitor.completed(reply) {
                            ui.inference_discarded("Portable guidance matched the completed response; no attempted tools will execute.");
                            break Err(anyhow::Error::new(hit));
                        }
                        if let Some(failure) = &monitor.failure {
                            ui.inference_discarded("Portable regex coverage limit reached; no attempted tools will execute.");
                            break Err(anyhow::anyhow!("{failure}"));
                        }
                    }
                    if let (Some(progress), Ok(reply)) = (&mut progress, &result)
                        && reply.completion_tokens.is_some()
                    {
                        let mut reported = llm::ModelProgress::new(llm::InferencePhase::Generating);
                        reported.output_tokens = reply.completion_tokens;
                        reported.prompt_tokens = reply.prompt_tokens;
                        reported.tokens_per_second = reply.decode_tokens_per_second;
                        progress.observe(reported, Instant::now());
                        ui.model_progress(&progress.value);
                    }
                    if let (Some(context), Ok(reply)) = (&context, &result) {
                        let (tokens, estimated) =
                            context.finish(reply.prompt_tokens, reply.completion_tokens);
                        ui.context_usage(tokens, estimated);
                    }
                    if thinking_loop_reason.is_none() && result.is_ok() {
                        thinking_loop_reason = [reasoning_loop.take(), text_loop.take()]
                            .into_iter()
                            .flatten()
                            .find_map(|mut guard| guard.flush());
                    }
                    break result;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    break Err(anyhow::anyhow!("model worker ended without a result"));
                }
            }
            // Pump input even when a role's hidden text continuously fills the event queue.
            if last_tick.elapsed() >= Duration::from_millis(80) {
                if stalled.is_none() {
                    ui.model_wait(last_progress.elapsed());
                }
                ui.heartbeat();
                on_idle(ui);
                if external_interrupt.load(Ordering::SeqCst) {
                    ui.request_phase(RequestPhase::Cancelling);
                    cancel_request.store(true, Ordering::SeqCst);
                } else if stalled.is_none()
                    && !cancel_request.load(Ordering::SeqCst)
                    && let Some(review) = review.as_deref_mut()
                    && let Some(nudge) = review.tick(
                        Instant::now(),
                        reasoning_only && restart_state.load(Ordering::SeqCst) == OPEN,
                        ui,
                    )
                    && !external_interrupt.load(Ordering::SeqCst)
                    && restart_state
                        .compare_exchange(OPEN, CLAIMED, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                {
                    cancel_request.store(true, Ordering::SeqCst);
                    review.cutoff();
                    ui.request_phase(RequestPhase::Cancelling);
                    use crate::agent::behavior::session_review::ReasoningNudge;
                    if matches!(
                        nudge,
                        ReasoningNudge::Repetition | ReasoningNudge::ReviewRetry
                    ) {
                        // The caller reports and records it with the other loop stops.
                        break Err(anyhow::Error::from(nudge).context(Stopped {
                            evidence: LoopEvidence::new(
                                LoopKind::Phrase,
                                review.stream.longest_excerpt(),
                            ),
                            reply: std::mem::take(&mut streamed_reply),
                        }));
                    }
                    ui.inference_discarded(&format!("{}. Restarting this request with a session behavior review; completed work is kept.", nudge.description()));
                    break Err(nudge.into());
                } else if stalled.is_none()
                    && silence_exceeded(
                        generation_silence_limit(
                            silence_limit,
                            buffering_tool_arguments
                                || (call_may_be_unannounced && telemetry.output == 0),
                        ),
                        local_model,
                        generating,
                        backing_off,
                        last_progress.elapsed(),
                    )
                {
                    stalled = Some(last_progress.elapsed().as_secs());
                    ui.request_phase(RequestPhase::Cancelling);
                    cancel_request.store(true, Ordering::SeqCst);
                    ui.inference_discarded("Silent inference detected; cancelling only this request. The task and completed work are preserved.");
                }
                if local_model
                    && !generating
                    && !backing_off
                    && !cancel_request.load(Ordering::SeqCst)
                    && let Some(message) = stall_notice.poll(last_response.elapsed())
                {
                    ui.notice(&message);
                }
                last_tick = Instant::now();
            }
        };
        // A UI/journal failure can exit without consuming Finished. Disconnect the
        // byte-bounded payload queue before joining so a blocked callback wakes.
        cancel_request.store(true, Ordering::SeqCst);
        drafts.clear(ui);
        rx.cancel();
        if worker.join().is_err() {
            return Err(anyhow::anyhow!("model worker panicked"));
        }
        if external_interrupt.load(Ordering::SeqCst) {
            ui.request_phase(RequestPhase::Cancelling);
            return Err(llm::Interrupted.into());
        }
        if let Some(count) = header_runaway {
            return Err(anyhow::Error::new(llm::errors::ThinkingLoop(format!(
                "{count} consecutive reasoning headers without a tool call"
            )))
            .context(crate::agent::safety::stream_guards::GeminiHeaderRunaway { count })
            .context(Stopped {
                evidence: LoopEvidence::new(LoopKind::HeaderRun, ""),
                reply: streamed_reply,
            }));
        }
        if let Some(reason) = thinking_loop_reason {
            // A detector always leaves evidence with its reason.
            let evidence =
                loop_evidence.unwrap_or_else(|| LoopEvidence::new(LoopKind::ExactCycle, ""));
            return Err(
                anyhow::Error::new(llm::errors::ThinkingLoop(reason)).context(Stopped {
                    evidence,
                    reply: streamed_reply,
                }),
            );
        }
        result
    });
    if let Some(review) = review {
        review.end_span(ui);
    }
    ui.provider_retry_control(None);
    ui.request_finished(result.is_ok());
    result
}

#[cfg(test)]
mod silence_tests;

#[cfg(test)]
mod streaming_safety_tests;

#[cfg(test)]
mod delivery_tests;
