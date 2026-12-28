//! Protocol handshake, capability negotiation, wire framing, and stdio frame reading for `dial rpc`.
//!
//! Extracted from `rpc.rs` without changing method names, event order, error codes, or shutdown
//! semantics.
use super::{
    CLEANUP_TIMEOUT, MAX_MEMORY_COMMAND_BYTES, MAX_SEED_ENTRY_BYTES, MAX_SEED_MESSAGES,
    MAX_STEERING, MESSAGE_RECORD_MAX_BYTES, MESSAGES_PAGE_BYTES, MESSAGES_PAGE_DEFAULT,
    MESSAGES_PAGE_MAX, TOOL_RESULT_EVENT_BYTES, live_snapshot,
};
use anyhow::Result;
use dial_protocol::{
    DEFAULT_PROTOCOL_VERSION, ErrorCode, METHODS, PRINT_REQUEST_BYTES, SUPPORTED_PROTOCOL_VERSIONS,
};
use serde_json::{Value, json};
use std::{
    io::BufRead,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, TryLockError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub(super) const MAX_REQUEST: usize = dial_protocol::RPC_REQUEST_BYTES;
/// ACP clients may send larger frames (embedded resources and images).
pub(super) const MAX_ACP_REQUEST: usize = 8 * MAX_REQUEST;

/// Largest request line the reader accepts on this transport.
pub(super) fn request_limit(acp: bool) -> usize {
    if acp { MAX_ACP_REQUEST } else { MAX_REQUEST }
}

/// Capabilities a transport lacks: ACP has no custom question input, no live voice, no host tool or
/// host URI bridge, no provider sign-in, and no session administration, settings, checkpoint,
/// workspace-directory, background-job, session-control or schema methods (these are native
/// `dial rpc` capabilities).
pub(super) fn capability_available(capability: &str, acp: bool) -> bool {
    !(acp
        && matches!(
            capability,
            "questions"
                | "live_voice"
                | "host_tools"
                | "host_uris"
                | "auth"
                | "session_admin"
                | "settings"
                | "model_selection"
                | "checkpoints"
                | "extensions"
                | "workspace"
                | "jobs"
                | "session_control"
                | "schema"
                | "benchmarks"
                | "workflows"
                | "side_threads"
                | "schedules"
                | "research"
                | "collaboration"
                | "usage"
                | "checks"
                | "evidence"
                | "diagnostics"
                | "skills"
                | "peer_coordination"
        ))
}

/// The first event of every connection: identity, negotiation data and the limits the reader and
/// handlers actually enforce.
pub(crate) fn ready_frame(
    session_id: &str,
    model: &str,
    tools: Value,
    image_input: bool,
    acp: bool,
) -> Value {
    let methods: Vec<&str> = METHODS
        .iter()
        .filter(|method| capability_available(method.capability, acp))
        .map(|method| method.name)
        .collect();
    let mut capabilities: Vec<&str> = Vec::new();
    for method in METHODS {
        if capability_available(method.capability, acp)
            && !capabilities.contains(&method.capability)
        {
            capabilities.push(method.capability);
        }
    }
    let question_input = if acp {
        json!({"supported":false,"reason":"ACP custom input capability was not negotiated"})
    } else {
        json!({"supported":true,"protocol":1,"presentation_ack_required":true,"answer_method":"question_answer","presentation_method":"question_presented","skip":true,"images":"explicit_user_paths","preview":"text"})
    };
    json!({
        "event":"ready",
        "engine_version":crate::build_info::VERSION,
        "protocol_version":DEFAULT_PROTOCOL_VERSION,
        "supported_protocol_versions":SUPPORTED_PROTOCOL_VERSIONS,
        "session_id":session_id,
        "model":model,
        "tools":tools,
        "image_input":image_input,
        "features":{"type_context":true,"client_context":true,"identity_context":true,"live_identity_address":!acp,"live_wake_word":!acp,"live_wake_chats":!acp,"live_wake_routes":!acp,"prepare_local_model":true,"new_session_setup":!acp,"worker_draft_collaboration":!acp,"draft_review":!acp,"unattended_send":!acp,"require_slash_command":!acp,"keyed_send_options":!acp,"pinned_fork_journal":!acp,"live_screen_change":!acp,"live_listen_images":!acp,"live_utterance_images":!acp,"send_no_tools":!acp,"companion_notice":!acp,"companion_ack":!acp && super::companion_conversation(),"spoken_replies":!acp && super::ReplySurface::desktop() == super::ReplySurface::Chat},
        "methods":methods,
        "capabilities":capabilities,
        "limits":{
            "max_request_bytes":request_limit(acp),
            "max_pending_steering":MAX_STEERING,
            "max_seed_messages":MAX_SEED_MESSAGES,
            "max_seed_message_bytes":MAX_SEED_ENTRY_BYTES,
            "max_memory_command_bytes":MAX_MEMORY_COMMAND_BYTES,
            "messages_page_default":MESSAGES_PAGE_DEFAULT,
            "messages_page_max":MESSAGES_PAGE_MAX,
            "messages_page_max_bytes":MESSAGES_PAGE_BYTES,
            "message_record_max_bytes":MESSAGE_RECORD_MAX_BYTES,
            "tool_result_event_bytes":TOOL_RESULT_EVENT_BYTES,
        },
        "question_input":question_input,
    })
}

pub(super) struct Output {
    pub(super) acp: Option<crate::acp::Adapter>,
    /// Negotiated protocol version; `DEFAULT_PROTOCOL_VERSION` until the client sends `hello`.
    pub(super) protocol: u32,
    /// Set by `hello {interactive:true}`: a person answers approvals and questions, so the engine
    /// may ask (directory grants, recovery choices, draft review). Off by default for scripts.
    pub(super) interactive: bool,
    pub(super) draft_review: bool,
    /// Cleared by `hello {tree_events:false}`: the client renders the legacy events alone, so the
    /// execution-tree stream (`state_reset`, `state_node`, `state_delta`) is not sent and only
    /// `inference_done` marks each successful top-level model request.
    pub(super) tree_events: bool,
    /// Envelope fields stamped on every plain-RPC event (ACP frames are mapped, not stamped).
    pub(super) envelope: Envelope,
}

/// Attribution for plain-RPC events. `seq` is assigned under the same lock that reserves the
/// output position, so it increases in stdout order with no gaps; a gap means a lost frame.
#[derive(Default)]
pub(super) struct Envelope {
    pub(super) seq: u64,
    /// Session the actor was serving when the event was produced.
    pub(super) session_id: Option<String>,
    /// Id of the actor request in flight, or null for background work between requests.
    pub(super) request_id: Value,
    pub(super) live: live_snapshot::LiveSnapshot,
}

impl Envelope {
    pub(super) fn stamp(&mut self, value: &mut Value) {
        let Some(event) = value.as_object_mut().filter(|v| v.contains_key("event")) else {
            return;
        };
        if matches!(
            event.get("event").and_then(Value::as_str),
            Some("ready" | "active_session")
        ) && let Some(session) = event.get("session_id").and_then(Value::as_str)
        {
            self.session_id = Some(session.to_owned());
            if event.get("event").and_then(Value::as_str) == Some("ready") {
                self.request_id = Value::Null;
            }
        }
        self.seq += 1;
        event.insert("seq".into(), json!(self.seq));
        if !event.contains_key("session_id")
            && let Some(session) = &self.session_id
        {
            event.insert("session_id".into(), json!(session));
        }
        event
            .entry("request_id")
            .or_insert_with(|| self.request_id.clone());
        self.live.observe(value);
    }
}

/// A request failure with a stable machine code. Protocol 2 clients receive the code next to the
/// message; protocol 1 clients receive the message alone.
#[derive(Debug)]
pub(crate) struct RequestError {
    pub(crate) code: ErrorCode,
    pub(crate) message: String,
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RequestError {}

/// A request failure carrying a stable protocol-2 code; [`ErrorCode`] documents each one.
/// Uncoded failures are reported as `failed`.
pub(crate) fn coded(code: ErrorCode, error: impl std::fmt::Display) -> anyhow::Error {
    anyhow::Error::new(RequestError {
        code,
        message: format!("{error:#}"),
    })
}

/// An optional boolean `hello` parameter; absent or null means `default`.
pub(super) fn hello_flag(params: &Value, key: &str, default: bool) -> Result<bool> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(coded(
            ErrorCode::InvalidParams,
            format!("{key} must be a boolean"),
        )),
    }
}

/// Validate the parameter object for methods that explicitly reject unknown fields.
pub(super) fn check_keys(params: &Value, allowed: &[&str], method: &str) -> Result<()> {
    let fields = params.as_object().ok_or_else(|| {
        coded(
            ErrorCode::InvalidParams,
            format!("{method} requires params"),
        )
    })?;
    match fields.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(unknown) => Err(coded(
            ErrorCode::InvalidParams,
            format!("{method} does not accept params.{unknown}"),
        )),
        None => Ok(()),
    }
}

/// Whether the native endpoint serves this name (ACP validates its own methods).
pub(super) fn known_method(method: &str) -> bool {
    dial_protocol::method(method).is_some()
}

/// The error for a method this endpoint does not serve; the actor returns the same one.
pub(crate) fn unknown_method() -> anyhow::Error {
    anyhow::Error::new(RequestError {
        code: ErrorCode::UnknownMethod,
        message: "unknown RPC method".to_owned(),
    })
}

/// Highest served protocol version the client can speak. A client that asks for a version older
/// than every served one gets a coded error listing what this build serves.
pub(super) fn negotiated_version(requested: u64) -> Result<u32> {
    SUPPORTED_PROTOCOL_VERSIONS
        .iter()
        .copied()
        .filter(|version| u64::from(*version) <= requested)
        .max()
        .ok_or_else(|| {
            anyhow::Error::new(RequestError {
                code: ErrorCode::UnsupportedProtocolVersion,
                message: format!(
                    "protocol_version {requested} is not supported; supported: {SUPPORTED_PROTOCOL_VERSIONS:?}"
                ),
            })
        })
}

/// Pure negotiation shared by the controller and the non-owning compatibility probe. Only the
/// controller applies the negotiated settings to a live RPC output stream.
pub(super) struct Hello {
    pub(super) version: u32,
    pub(super) interactive: bool,
    pub(super) tree_events: bool,
    pub(super) draft_review: bool,
}

impl Hello {
    pub(super) fn parse(params: &Value, acp: bool) -> Result<Self> {
        let requested = params["protocol_version"]
            .as_u64()
            .ok_or_else(|| coded(ErrorCode::InvalidParams, "protocol_version required"))?;
        let version = negotiated_version(requested)?;
        let interactive = hello_flag(params, "interactive", false)? && !acp;
        let tree_events = hello_flag(params, "tree_events", true)?;
        let draft_review = hello_flag(params, "draft_review", false)?;
        if draft_review && (!interactive || version < 2) {
            return Err(coded(
                ErrorCode::InvalidParams,
                "draft review requires an interactive protocol 2 connection",
            ));
        }
        Ok(Self {
            version,
            interactive,
            tree_events,
            draft_review,
        })
    }

    pub(super) fn reply(&self) -> Value {
        json!({"protocol_version":self.version,"supported_protocol_versions":SUPPORTED_PROTOCOL_VERSIONS,"interactive":self.interactive,"tree_events":self.tree_events,"draft_review":self.draft_review})
    }
}

enum Batch {
    Single(Value),
    Mapped(Vec<Value>),
}

#[derive(Clone)]
pub(super) struct Sender {
    pub(super) output: Arc<Mutex<Output>>,
    pub(super) writer: crate::output::StdoutWriter,
    pub(super) failed: Arc<AtomicBool>,
    pub(super) failure: Arc<OnceLock<String>>,
}

/// A response position fenced under the same lock as its snapshot's event watermark.
/// An abandoned reservation publishes no bytes, but must still release all later tickets.
pub(super) struct ReservedReply {
    sender: Sender,
    ticket: Option<u64>,
    protocol: u32,
}

impl ReservedReply {
    pub(super) fn complete(mut self, id: &Value, result: Result<Value>) {
        let frame = Sender::result_frame(id, result, self.protocol);
        let published = self.sender.publish(
            self.ticket.expect("reserved response"),
            Batch::Single(frame),
        );
        // json_batch closes its ticket even when publication returns an error.
        self.ticket = None;
        if let Err(error) = published {
            self.sender.fail(&error);
        }
    }
}

impl Drop for ReservedReply {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket.take()
            && let Err(error) = self.sender.publish(ticket, Batch::Mapped(Vec::new()))
        {
            self.sender.fail(&error);
        }
    }
}

impl Sender {
    pub(super) fn new(
        writer: crate::output::StdoutWriter,
        acp: Option<crate::acp::Adapter>,
        envelope: Envelope,
    ) -> Self {
        Self {
            output: Arc::new(Mutex::new(Output {
                acp,
                protocol: DEFAULT_PROTOCOL_VERSION,
                interactive: false,
                draft_review: false,
                tree_events: true,
                envelope,
            })),
            writer,
            failed: Arc::new(AtomicBool::new(false)),
            failure: Arc::new(OnceLock::new()),
        }
    }

    pub(super) fn unavailable(&self) -> bool {
        self.failed.load(Ordering::SeqCst) || self.writer.is_disconnected() || self.writer.failed()
    }

    pub(super) fn mapping(&self) -> Result<MutexGuard<'_, Output>> {
        let started = Instant::now();
        loop {
            anyhow::ensure!(!self.unavailable(), "control transport disconnected");
            match self.output.try_lock() {
                Ok(output) => return Ok(output),
                Err(TryLockError::Poisoned(_)) => {
                    anyhow::bail!("control protocol ownership poisoned")
                }
                Err(TryLockError::WouldBlock) => {
                    anyhow::ensure!(
                        started.elapsed() < CLEANUP_TIMEOUT,
                        "control protocol owner made no progress for 10 seconds"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    pub(super) fn fail(&self, error: &anyhow::Error) {
        let _ = self.failure.set(format!("{error:#}"));
        self.failed.store(true, Ordering::SeqCst);
        self.writer.disconnect();
    }

    fn publish(&self, ticket: u64, batch: Batch) -> Result<()> {
        match batch {
            Batch::Single(value) => self.writer.json_batch(ticket, std::iter::once(value))?,
            Batch::Mapped(values) => self.writer.json_batch(ticket, values)?,
        }
        Ok(())
    }

    /// Returns false when the event was not published (ACP dropped it or the transport failed).
    pub(super) fn emit(&self, mut value: Value) -> bool {
        let result = (|| -> Result<bool> {
            let (ticket, batch) = {
                let mut guard = self.mapping()?;
                let output = &mut *guard;
                let batch = match &mut output.acp {
                    Some(acp) => {
                        let values = acp.emit(value);
                        if values.is_empty() {
                            return Ok(false);
                        }
                        Batch::Mapped(values)
                    }
                    None => {
                        output.envelope.stamp(&mut value);
                        Batch::Single(value)
                    }
                };
                (self.writer.reserve(), batch)
            };
            self.publish(ticket, batch)?;
            Ok(true)
        })();
        match result {
            Ok(published) => published,
            Err(error) => {
                self.fail(&error);
                false
            }
        }
    }

    pub(super) fn receive(&self, value: Value) -> Result<Option<Value>> {
        let result = (|| -> Result<Option<Value>> {
            let (request, batch) = {
                let mut output = self.mapping()?;
                let Some(acp) = &mut output.acp else {
                    return Ok(Some(value));
                };
                let (request, replies) = acp.receive(value);
                let batch = if replies.is_empty() {
                    None
                } else {
                    Some((self.writer.reserve(), Batch::Mapped(replies)))
                };
                (request, batch)
            };
            if let Some((ticket, batch)) = batch {
                self.publish(ticket, batch)?;
            }
            Ok(request)
        })();
        if let Err(error) = &result {
            self.fail(error);
        }
        result
    }

    /// Negotiated protocol version of this connection.
    pub(super) fn protocol(&self) -> u32 {
        self.mapping()
            .map_or(DEFAULT_PROTOCOL_VERSION, |output| output.protocol)
    }

    pub(super) fn negotiate(&self, hello: &Hello) -> Result<()> {
        let mut output = self.mapping()?;
        output.protocol = hello.version;
        output.interactive = hello.interactive;
        output.tree_events = hello.tree_events;
        output.draft_review = hello.draft_review;
        Ok(())
    }

    /// Whether this client takes the execution-tree events (see [`Output::tree_events`]).
    pub(super) fn tree_events(&self) -> bool {
        self.mapping().map_or(true, |output| output.tree_events)
    }

    /// Attribute later events to `session_id` and to the request in flight (null when idle).
    pub(super) fn attribute(&self, session_id: &str, request_id: Value) {
        if let Ok(mut output) = self.mapping() {
            output.envelope.session_id = Some(session_id.to_owned());
            output.envelope.request_id = request_id;
        }
    }

    pub(super) fn reserve_reply(&self, output: &Output) -> Result<ReservedReply> {
        if output.acp.is_some() {
            return Err(unknown_method());
        }
        Ok(ReservedReply {
            sender: self.clone(),
            ticket: Some(self.writer.reserve()),
            protocol: output.protocol,
        })
    }

    pub(super) fn result(&self, id: &Value, result: Result<Value>) {
        self.emit(Self::result_frame(id, result, self.protocol()));
    }

    /// A failed request's message is for a person: recovery guidance addressed to the model is
    /// left out, as in the TUI and print mode.
    pub(super) fn result_frame(id: &Value, result: Result<Value>, protocol: u32) -> Value {
        match result {
            Ok(v) => json!({"id":id,"result":v}),
            Err(e) if protocol >= 2 => {
                let code = e
                    .downcast_ref::<RequestError>()
                    .map_or(ErrorCode::Failed, |error| error.code)
                    .as_str();
                json!({"id":id,"error":{"code":code,"message":crate::agent::user_failure_text(&e)}})
            }
            Err(e) => json!({"id":id,"error":{"message":crate::agent::user_failure_text(&e)}}),
        }
    }

    pub(super) fn protocol_error(&self, message: &str, parse: bool) {
        let result = (|| -> Result<()> {
            let (ticket, value) = {
                let output = self.mapping()?;
                let value = if output.acp.is_some() {
                    json!({"jsonrpc":"2.0","id":null,"error":{"code":if parse {-32700} else {-32600},"message":message}})
                } else {
                    json!({"id":null,"error":{"message":message}})
                };
                (self.writer.reserve(), value)
            };
            self.publish(ticket, Batch::Single(value))
        })();
        if let Err(error) = result {
            self.fail(&error);
        }
    }
}

#[cfg(test)]
pub(super) fn read_request(
    reader: &mut impl BufRead,
) -> std::io::Result<Option<Result<Vec<u8>, &'static str>>> {
    read_request_limit(reader, MAX_REQUEST)
}

#[cfg(any(unix, test))]
pub(super) fn read_request_limit(
    reader: &mut impl BufRead,
    limit: usize,
) -> std::io::Result<Option<Result<Vec<u8>, &'static str>>> {
    read_request_limit_with(reader, limit, |_| {
        #[cfg(unix)]
        {
            let mut poll = libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: poll points to one initialized descriptor and waits only 25 ms.
            if unsafe { libc::poll(&mut poll, 1, 25) } < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
        #[cfg(windows)]
        std::thread::sleep(Duration::from_millis(25));
        Ok(())
    })
}

pub(super) fn read_request_limit_with<R: BufRead>(
    reader: &mut R,
    limit: usize,
    mut wait_readable: impl FnMut(&mut R) -> std::io::Result<()>,
) -> std::io::Result<Option<Result<Vec<u8>, &'static str>>> {
    let mut bytes = Vec::new();
    let mut oversized = false;
    let limit_error = match limit {
        MAX_REQUEST => "RPC request exceeds 1 MiB",
        MAX_ACP_REQUEST => "ACP request exceeds 8 MiB",
        PRINT_REQUEST_BYTES => "private print RPC request exceeds 96 MiB",
        _ => "RPC frame exceeds transport limit",
    };
    loop {
        let buffer = match reader.fill_buf() {
            Ok(buffer) => buffer,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                // A terminal can share stdout's open-file description; preserve partial input
                // while its status flags are nonblocking rather than treating EAGAIN as EOF.
                wait_readable(reader)?;
                continue;
            }
            Err(error) => return Err(error),
        };
        if buffer.is_empty() {
            return Ok(if bytes.is_empty() && !oversized {
                None
            } else if oversized {
                Some(Err(limit_error))
            } else {
                Some(Ok(bytes))
            });
        }
        let used = buffer
            .iter()
            .position(|b| *b == b'\n')
            .map_or(buffer.len(), |at| at + 1);
        let ended = buffer[used - 1] == b'\n';
        if !oversized {
            // Only a real line terminator is exempt from the payload limit. Reserving an
            // unconditional extra byte also accepts oversized requests ending at EOF.
            if bytes.len().saturating_add(used - usize::from(ended)) > limit {
                oversized = true;
                bytes.clear();
            } else {
                bytes.extend_from_slice(&buffer[..used]);
            }
        }
        reader.consume(used);
        if ended {
            if oversized {
                return Ok(Some(Err(limit_error)));
            }
            bytes.pop();
            return Ok(Some(Ok(bytes)));
        }
    }
}

pub(super) type StdioFrames =
    mpsc::Receiver<std::io::Result<Option<Result<Vec<u8>, &'static str>>>>;

pub(super) fn read_stdio(max_request: usize) -> Result<StdioFrames> {
    // Stdin can remain open after stdout breaks. A dedicated reader lets the controller observe
    // failed output/cancellation without waiting forever for another client line.
    #[cfg(windows)]
    let stdin_reader = crate::platform::io::duplicate_stdin_reader()?;
    let (input_tx, input_rx) = mpsc::sync_channel(8);
    thread::spawn(move || {
        #[cfg(unix)]
        let stdin = std::io::stdin();
        #[cfg(unix)]
        let mut input = stdin.lock();
        #[cfg(windows)]
        let mut input = std::io::BufReader::new(stdin_reader);
        loop {
            #[cfg(unix)]
            let line = read_request_limit(&mut input, max_request);
            #[cfg(windows)]
            let line = read_request_limit_with(&mut input, max_request, |input| {
                input
                    .get_mut()
                    .wait_readable(Duration::from_millis(25))
                    .map(|_| ())
            });
            let finished = !matches!(&line, Ok(Some(_)));
            // EOF is a FIFO marker, not a broken output transport. The controller must
            // consume every preceding line before beginning cancellation and cleanup.
            if input_tx.send(line).is_err() || finished {
                break;
            }
        }
    });
    Ok(input_rx)
}
