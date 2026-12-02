//! Versioned newline-delimited JSON control protocol. Stdin is control, stdout is JSON only.
use crate::agent::workflow::todo::TodoList;
use crate::agent::{Agent, Decision, Ui, make_backend};
use crate::config::paths::Layout;
use crate::config::types::Config;
use crate::runtime::tool_output::ToolOutput;
use crate::storage::session::{Session, SessionMeta};
use anyhow::{Context, Result};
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

mod actor;
mod auth;
mod checkpoints;
mod checks;
mod client_fs;
mod collaboration;
mod diagnostics;
mod extensions;
mod host_tools;
mod host_uris;
mod images;
mod integrations;
mod jobs;
mod live_snapshot;
mod maintenance;
mod models;
mod parity;
mod peers;
mod permissions;
mod read_jobs;
mod reports;
mod research;
mod sessions;
mod settings;
mod side_control;
mod skills;
mod training;
mod tree;
mod workflows;
/// Wire vocabulary shared with clients: versions, the method table and error codes.
pub use dial_protocol::PROTOCOL_VERSION;
use dial_protocol::{DEFAULT_PROTOCOL_VERSION, ErrorCode, METHODS, SUPPORTED_PROTOCOL_VERSIONS};
const MAX_REQUEST: usize = 1024 * 1024;
/// ACP clients may send larger frames (embedded resources and images).
const MAX_ACP_REQUEST: usize = 8 * MAX_REQUEST;
/// Queued `steer` messages per active turn.
const MAX_STEERING: usize = 8;
const MAX_SEED_MESSAGES: usize = 200;
const MAX_SEED_ENTRY_BYTES: usize = 1024 * 1024;
const MAX_MEMORY_COMMAND_BYTES: usize = 8192;
const MESSAGES_PAGE_DEFAULT: u64 = 50;
const MESSAGES_PAGE_MAX: u64 = 500;
/// Serialized bytes one `messages_page` reply may carry. A page stops before the record that would
/// exceed it, so pages of large records stay far inside the client's frame limit. The first record
/// of a page is always admitted, so every page makes progress.
const MESSAGES_PAGE_BYTES: usize = 4 * 1024 * 1024;
/// Largest record a page can carry. The client reads at most 64 MiB per frame; this is the same
/// budget the recovery snapshot is held to. A larger record is refused by name (`refused`), never
/// clipped, stubbed or silently skipped.
const MESSAGE_RECORD_MAX_BYTES: usize = live_snapshot::MAX_RECOVERY_SNAPSHOT_BYTES;
/// `tool_result` events clip their text to this many bytes (the model-visible result is unchanged).
const TOOL_RESULT_EVENT_BYTES: usize = 24 * 1024;

/// Largest request line the reader accepts on this transport.
fn request_limit(acp: bool) -> usize {
    if acp { MAX_ACP_REQUEST } else { MAX_REQUEST }
}

mod client_context;
mod identity_context;
mod type_context;

/// Capabilities a transport lacks: ACP has no custom question input, no live voice, no host tool or
/// host URI bridge, no provider sign-in, and no session administration, settings, checkpoint,
/// workspace-directory, background-job, session-control or schema methods (these are native
/// `dial rpc` capabilities).
fn capability_available(capability: &str, acp: bool) -> bool {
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
    // `dial_protocol::METHODS` is the one method table: `ready` derives its method and
    // capability lists from it, `docs/rpc-schema.json` is tested against it, and a source scan
    // test keeps it equal to the methods the dispatchers match.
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
        json!({"supported":true,"protocol":1,"presentation_ack_required":true,"answer_method":"question_answer","presentation_method":"question_presented","images":"explicit_user_paths","preview":"text"})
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
        "features":{"type_context":true,"client_context":true,"identity_context":true,"prepare_local_model":true,"worker_draft_collaboration":!acp},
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
/// Admission and pending input share one lock so settlement cannot race a late steer.
#[derive(Default)]
struct Steering {
    turn: Option<(String, Value)>,
    pending: Vec<String>,
}
impl Steering {
    fn begin(&mut self, session: &str, request: Value) {
        self.pending.clear();
        self.turn = Some((session.to_owned(), request));
    }

    fn end(&mut self) -> usize {
        self.turn = None;
        let discarded = self.pending.len();
        self.pending.clear();
        discarded
    }

    fn enqueue(&mut self, text: &str, session: Option<&str>) -> Result<()> {
        let Some((active, _)) = &self.turn else {
            return Err(coded(ErrorCode::NotPending, "no active steerable turn"));
        };
        if session.is_some_and(|session| session != active) {
            return Err(coded(
                ErrorCode::NotPending,
                "that session has no active turn",
            ));
        }
        if self.pending.len() >= MAX_STEERING {
            return Err(coded(ErrorCode::Busy, "steering queue full"));
        }
        self.pending.push(text.to_owned());
        Ok(())
    }
}

struct Output {
    acp: Option<crate::acp::Adapter>,
    /// Negotiated protocol version; `DEFAULT_PROTOCOL_VERSION` until the client sends `hello`.
    protocol: u32,
    /// Set by `hello {interactive:true}`: a person answers approvals and questions, so the engine
    /// may ask (directory grants, recovery choices, draft review). Off by default for scripts.
    interactive: bool,
    /// Cleared by `hello {tree_events:false}`: the client renders the legacy events alone, so the
    /// execution-tree stream (`state_reset`, `state_node`, `state_delta`) is not sent and only
    /// `inference_done` marks each successful top-level model request.
    tree_events: bool,
    /// Envelope fields stamped on every plain-RPC event (ACP frames are mapped, not stamped).
    envelope: Envelope,
}
/// Attribution for plain-RPC events. `seq` is assigned under the same lock that reserves the
/// output position, so it increases in stdout order with no gaps; a gap means a lost frame.
#[derive(Default)]
struct Envelope {
    seq: u64,
    /// Session the actor was serving when the event was produced.
    session_id: Option<String>,
    /// Id of the actor request in flight, or null for background work between requests.
    request_id: Value,
    live: live_snapshot::LiveSnapshot,
}
impl Envelope {
    fn stamp(&mut self, value: &mut Value) {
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
pub(super) struct RequestError {
    pub(super) code: ErrorCode,
    pub(super) message: String,
}
impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for RequestError {}
/// A request failure carrying a stable protocol-2 code; [`ErrorCode`] documents each one.
/// Uncoded failures are reported as `failed`.
pub(super) fn coded(code: ErrorCode, error: impl std::fmt::Display) -> anyhow::Error {
    anyhow::Error::new(RequestError {
        code,
        message: format!("{error:#}"),
    })
}

/// An optional boolean `hello` parameter; absent or null means `default`.
fn hello_flag(params: &Value, key: &str, default: bool) -> Result<bool> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(coded(
            ErrorCode::InvalidParams,
            format!("{key} must be a boolean"),
        )),
    }
}

/// A successful top-level model request: the boundary between model rounds that legacy-event
/// clients need to keep earlier answers when a later request is retried.
fn ends_model_request(node: &crate::runtime::Node) -> bool {
    node.kind == "inference"
        && node.parent.is_none()
        && node.result.phase == crate::runtime::Phase::Completed
}

/// Validate the parameter object for methods that explicitly reject unknown fields.
fn check_keys(params: &Value, allowed: &[&str], method: &str) -> Result<()> {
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

fn task_status_id(params: &Value) -> Result<Option<&str>> {
    match params.get("id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) => Ok(Some(id)),
        Some(_) => Err(coded(
            ErrorCode::InvalidParams,
            "task_status id must be a string",
        )),
    }
}

fn live_task_status(
    out: &Sender,
    cache: &Mutex<QueryProjection>,
    id: &Value,
    params: &Value,
) -> Result<()> {
    let worker = task_status_id(params)?;
    let (tasks, reply) = {
        let projection = cache.lock().unwrap_or_else(|p| p.into_inner());
        let output = out.mapping()?;
        anyhow::ensure!(
            projection.state["session_id"].as_str() == output.envelope.session_id.as_deref(),
            coded(ErrorCode::Busy, "session is changing")
        );
        let tasks = projection
            .tasks
            .clone()
            .ok_or_else(|| coded(ErrorCode::Busy, "worker status unavailable"))?;
        (tasks, out.reserve_reply(&output)?)
    };
    reply.complete(id, tasks.status(worker).map_err(anyhow::Error::msg));
    Ok(())
}

fn change_approval(approval: &crate::config::types::LiveApproval, params: &Value) -> Result<Value> {
    let mode: crate::config::types::Approval = serde_json::from_value(params["mode"].clone())
        .map_err(|_| {
            coded(
                ErrorCode::InvalidParams,
                "set_approval requires params.mode: ask, write, auto, readonly or yolo",
            )
        })?;
    approval.set(mode);
    Ok(json!({"approval":mode,"description":mode.description()}))
}

fn live_approval_change(
    cache: &Mutex<QueryProjection>,
    busy: &AtomicBool,
    prompt_queued: &AtomicBool,
    params: &Value,
) -> Result<Value> {
    let projection = cache.lock().unwrap_or_else(|p| p.into_inner());
    // During a session/configuration switch the last published handle may no longer be current.
    anyhow::ensure!(
        projection.turn_running
            || prompt_queued.load(Ordering::SeqCst)
            || !busy.load(Ordering::SeqCst),
        coded(ErrorCode::Busy, "session is changing")
    );
    let approval = projection
        .approval
        .as_ref()
        .ok_or_else(|| coded(ErrorCode::Busy, "session approval is unavailable"))?;
    change_approval(approval, params)
}

/// A plain RPC method listed in [`METHODS`].
fn known_method(method: &str) -> bool {
    dial_protocol::method(method).is_some()
}
/// The error for a method this endpoint does not serve; the actor returns the same one.
pub(super) fn unknown_method() -> anyhow::Error {
    anyhow::Error::new(RequestError {
        code: ErrorCode::UnknownMethod,
        message: "unknown RPC method".to_owned(),
    })
}
/// Highest served protocol version the client can speak. A client that asks for a version older
/// than every served one gets a coded error listing what this build serves.
fn negotiated_version(requested: u64) -> Result<u32> {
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
enum Batch {
    Single(Value),
    Mapped(Vec<Value>),
}
#[derive(Clone)]
struct Sender {
    output: Arc<Mutex<Output>>,
    writer: crate::output::StdoutWriter,
    failed: Arc<AtomicBool>,
    failure: Arc<OnceLock<String>>,
}

/// A response position fenced under the same lock as its snapshot's event watermark.
/// An abandoned reservation publishes no bytes, but must still release all later tickets.
struct ReservedReply {
    sender: Sender,
    ticket: Option<u64>,
    protocol: u32,
}

impl ReservedReply {
    fn complete(mut self, id: &Value, result: Result<Value>) {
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
    fn unavailable(&self) -> bool {
        self.failed.load(Ordering::SeqCst) || self.writer.is_disconnected() || self.writer.failed()
    }
    fn mapping(&self) -> Result<MutexGuard<'_, Output>> {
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
    fn fail(&self, error: &anyhow::Error) {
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
    fn emit(&self, mut value: Value) -> bool {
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
    fn receive(&self, value: Value) -> Result<Option<Value>> {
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
    fn protocol(&self) -> u32 {
        self.mapping()
            .map_or(DEFAULT_PROTOCOL_VERSION, |output| output.protocol)
    }
    fn negotiate(&self, version: u32, interactive: bool, tree_events: bool) -> Result<()> {
        let mut output = self.mapping()?;
        output.protocol = version;
        output.interactive = interactive;
        output.tree_events = tree_events;
        Ok(())
    }
    /// Whether this client takes the execution-tree events (see [`Output::tree_events`]).
    fn tree_events(&self) -> bool {
        self.mapping().map_or(true, |output| output.tree_events)
    }
    /// Attribute later events to `session_id` and to the request in flight (null when idle).
    fn attribute(&self, session_id: &str, request_id: Value) {
        if let Ok(mut output) = self.mapping() {
            output.envelope.session_id = Some(session_id.to_owned());
            output.envelope.request_id = request_id;
        }
    }
    fn reserve_reply(&self, output: &Output) -> Result<ReservedReply> {
        if output.acp.is_some() {
            return Err(unknown_method());
        }
        Ok(ReservedReply {
            sender: self.clone(),
            ticket: Some(self.writer.reserve()),
            protocol: output.protocol,
        })
    }

    fn result(&self, id: &Value, result: Result<Value>) {
        self.emit(Self::result_frame(id, result, self.protocol()));
    }

    /// A failed request's message is for a person: recovery guidance addressed to the model is
    /// left out, as in the TUI and print mode.
    fn result_frame(id: &Value, result: Result<Value>, protocol: u32) -> Value {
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
    fn protocol_error(&self, message: &str, parse: bool) {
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
#[derive(Clone)]
struct PendingQuestion {
    request: crate::agent::workflow::questions::QuestionRequest,
    presented: bool,
    deadline: Option<Instant>,
}
struct RpcUi {
    out: Sender,
    approvals: mpsc::Receiver<(String, Decision)>,
    pending_approval: Arc<Mutex<Option<String>>>,
    question_answers: mpsc::Receiver<(String, crate::agent::workflow::questions::QuestionOutcome)>,
    pending_question: Arc<Mutex<Option<PendingQuestion>>>,
    interrupt: Arc<AtomicBool>,
    input_disconnected: Arc<AtomicBool>,
    steering: Arc<Mutex<Steering>>,
    active: Arc<AtomicBool>,
    prompt_queued: Arc<AtomicBool>,
    next: u64,
    node_cursors: std::collections::BTreeMap<String, usize>,
    node_revisions: std::collections::BTreeMap<String, u64>,
    /// Last emitted metadata per node. Comparing it across revisions tells a text append from a metadata edit.
    node_meta: std::collections::BTreeMap<String, Value>,
    /// Model requests already reported with `inference_done` to a client without tree events.
    requests_done: std::collections::BTreeSet<String>,
    /// Set by runtime changes; the idle worker republishes the query projection when this is set.
    projection_dirty: bool,
    tree: Option<crate::runtime::Tree>,
}
impl RpcUi {
    fn request_approval(
        &mut self,
        tool: &str,
        summary: &str,
        call_id: Option<&str>,
        cancel: Option<&AtomicBool>,
        preview: Option<&crate::agent::safety::approval::ApprovalPreview>,
    ) -> Decision {
        self.next += 1;
        let approval_id = format!("approval-{}", self.next);
        if let Ok(mut pending) = self.pending_approval.lock() {
            *pending = Some(approval_id.clone());
        } else {
            return Decision::Deny;
        }
        let mut event =
            json!({"event":"approval","approval_id":approval_id,"tool":tool,"summary":summary});
        // The call card's ID lets clients attach the request to that exact call, even among same-name calls.
        if let Some(call_id) = call_id {
            event["call_id"] = json!(call_id);
        }
        if let Some(preview) = preview {
            event["approval_preview"] = json!({
                "session": preview.session,
                "project": preview.project,
                "unavailableReason": preview.unavailable_reason,
            });
        }
        let delivered = self.out.emit(event);
        // ACP without an active session drops the event: no client can answer it, so deny.
        let decision = if !delivered {
            Decision::Deny
        } else {
            loop {
                if self.interrupt.load(Ordering::SeqCst)
                    || self.out.unavailable()
                    || cancel.is_some_and(|flag| flag.load(Ordering::SeqCst))
                {
                    break Decision::Deny;
                }
                match self.approvals.recv_timeout(Duration::from_millis(100)) {
                    Ok((id, d)) if id == approval_id => break d,
                    Ok(_) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break Decision::Deny,
                }
            }
        };
        if delivered {
            // The request is no longer pending for any client once decided, so clients can retire it.
            self.out
                .emit(json!({"event":"approval_resolved","approval_id":approval_id}));
        }
        if let Ok(mut pending) = self.pending_approval.lock()
            && pending.as_deref() == Some(&approval_id)
        {
            *pending = None;
        }
        decision
    }
}
/// Everything a client renders about a node except its text. Comparing it across revisions tells a
/// text append apart from a metadata edit without copying the text.
fn node_metadata(node: &crate::runtime::Node) -> Value {
    json!({
        "kind": node.kind,
        "label": node.label,
        "parent": node.parent,
        "call_id": node.call_id,
        "presentation": node.presentation,
        "phase": node.result.phase,
        "execution": node.result.execution,
        "data": node.result.data,
    })
}
impl Ui for RpcUi {
    /// Plain RPC clients opt in through `hello`; ACP never collects free input this way.
    fn interactive_input(&self) -> bool {
        self.out
            .mapping()
            .is_ok_and(|output| output.acp.is_none() && output.interactive)
    }
    fn runtime(&mut self, tree: &crate::runtime::Tree) {
        if self.tree.as_ref().is_none_or(|old| !old.same(tree)) {
            self.node_cursors.clear();
            self.node_revisions.clear();
            self.node_meta.clear();
            self.requests_done.clear();
            self.tree = Some(tree.clone());
            self.projection_dirty = true;
            if self.out.tree_events() {
                self.out.emit(json!({"event":"state_reset"}));
            }
        }
    }
    fn heartbeat(&mut self) {
        if let Some(tree) = self.tree.clone() {
            for body in tree.bodies("worker") {
                self.result_node(&body);
            }
        }
    }
    fn maintenance_ready(&mut self) -> bool {
        !self.active.load(Ordering::SeqCst)
            && !self.prompt_queued.load(Ordering::SeqCst)
            && !self.out.unavailable()
    }
    fn result_node(&mut self, body: &crate::runtime::Body) {
        body.read(|node| {
            if self.node_revisions.insert(node.id.clone(), node.result.revision) == Some(node.result.revision) { return; }
            self.projection_dirty = true;
            let metadata = node_metadata(node);
            let metadata_changed = self.node_meta.insert(node.id.clone(), metadata.clone()).as_ref() != Some(&metadata);
            let len = node.result.text.len();
            let previous = self.node_cursors.insert(node.id.clone(), len);
            // Only growth of a running, non-worker node's text is a delta; anything else sends the node.
            let text_only = !metadata_changed && node.kind != "worker" && node.result.phase.is_running();
            if !self.out.tree_events() {
                if ends_model_request(node) && self.requests_done.insert(node.id.clone()) {
                    self.out.emit(json!({"event":"inference_done","id":node.id}));
                }
                return;
            }
            match previous {
                Some(bytes) if text_only && bytes <= len && node.result.text.is_char_boundary(bytes) => {
                    if bytes < len {
                        self.out.emit(json!({"event":"state_delta","id":node.id,"revision":node.result.revision,"append":&node.result.text[bytes..]}));
                    }
                }
                _ => {
                    self.out.emit(json!({"event":"state_node","node":node}));
                }
            }
        });
    }
    fn completion(&mut self, summary: &Value) {
        if summary["file_changes"].is_object() {
            self.out.emit(json!({"event":"turn_files", "file_changes":summary["file_changes"], "changeset":summary["changeset"]}));
        }
    }
    fn text_delta(&mut self, text: &str) {
        self.out.emit(json!({"event":"text","delta":text}));
    }
    fn tool_call_with_id(&mut self, call_id: &str, name: &str, summary: &str) {
        self.out
            .emit(json!({"event":"tool_call","call_id":call_id,"name":name,"summary":summary}));
    }
    fn tool_result_with_id(&mut self, call_id: &str, name: &str, output: &ToolOutput) {
        self.out.emit(json!({"event":"tool_result","call_id":call_id,"name":name,"text":crate::agent::safety::guard::clip_middle(&output.text,TOOL_RESULT_EVENT_BYTES),"is_error":output.is_error,"data":output.data,"status":crate::tools::ToolStatus::from_output(output),"effects":output.execution.effects,"changed_paths":output.execution.changed_paths}));
    }
    /// The terminal's card for this call, as fields a GUI renders without parsing summaries.
    fn tool_presentation(
        &mut self,
        call_id: &str,
        view: &crate::tools::surface::presentation::Presentation,
    ) {
        let mut card = json!({"event":"tool_card","call_id":call_id});
        if let (Some(card), Ok(Value::Object(fields))) =
            (card.as_object_mut(), serde_json::to_value(view))
        {
            card.extend(fields);
        }
        self.out.emit(card);
    }
    fn notice(&mut self, message: &str) {
        self.out.emit(json!({"event":"notice","message":message}));
    }
    fn received_message(&mut self, notice: &str, from: &str, text: &str) {
        self.out.emit(json!({
            "event":"notice", "message":notice, "received_message":{"from":from, "text":text}
        }));
    }
    /// Same `notice` event clients already read, plus the typed kind and lane for richer clients.
    fn event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
        self.out.emit(typed_notice(event));
    }
    fn model_progress(&mut self, progress: &crate::llm::ModelProgress) {
        self.out
            .emit(json!({"event":"model_progress","progress":progress}));
    }
    fn request_phase(&mut self, phase: crate::agent::RequestPhase) {
        use crate::agent::RequestPhase;
        if matches!(
            phase,
            RequestPhase::Waiting
                | RequestPhase::Backoff
                | RequestPhase::Retrying
                | RequestPhase::Cancelling
        ) {
            self.out
                .emit(json!({"event":"model_progress","progress":null}));
        }
    }
    fn context_usage(&mut self, tokens: u64, estimated: bool) {
        self.out
            .emit(json!({"event":"context_usage","tokens":tokens,"estimated":estimated}));
    }
    fn usage(&mut self, prompt: Option<u64>, output: Option<u64>, seconds: f64) {
        self.out.emit(json!({"event":"usage","prompt_tokens":prompt,"output_tokens":output,"seconds":seconds}));
    }
    fn efficiency(&mut self, report: &Value) {
        self.out.emit(json!({"event":"efficiency","report":report}));
    }
    fn check_passed_with_delivery(&mut self, open_count: &dyn Fn() -> usize) {
        self.out
            .emit(json!({"event":"check_passed","open_declared_deliverables":open_count()}));
    }
    fn tool_timing(&mut self, call_id: &str, name: &str, seconds: f64) {
        self.out
            .emit(json!({"event":"tool_timing","call_id":call_id,"name":name,"seconds":seconds}));
    }
    fn tool_output(&mut self, name: &str, text: &str) {
        self.out
            .emit(json!({"event":"tool_output","name":name,"delta":text}));
    }
    fn tool_output_with_id(&mut self, call_id: &str, name: &str, text: &str) {
        self.out.emit(tool_output_event(call_id, name, text));
    }
    fn tool_progress_with_id(&mut self, call_id: &str, name: &str, text: &str) {
        self.out.emit(tool_progress_event(call_id, name, text));
    }
    fn background_notice(&mut self, message: &str) {
        self.out
            .emit(json!({"event":"background","message":message}));
    }
    fn background_output(&mut self, name: &str, text: &str, replace: bool) {
        self.out
            .emit(json!({"event":"background","name":name,"message":text,"replace":replace}));
    }
    fn reasoning_delta(&mut self, text: &str) {
        self.out.emit(json!({"event":"reasoning","delta":text}));
    }
    fn tool_arguments_delta(&mut self, index: u64, id: &str, name: &str, delta: &str) {
        self.out.emit(
            json!({"event":"tool_arguments","index":index,"id":id,"name":name,"delta":delta}),
        );
    }
    fn cached_usage(&mut self, read: Option<u64>, write: Option<u64>) {
        self.out
            .emit(json!({"event":"cached_usage","read_tokens":read,"write_tokens":write}));
    }
    fn extension_panel(&mut self, title: &str, markdown: &str) {
        self.out
            .emit(json!({"event":"panel","title":title,"markdown":markdown}));
    }
    fn todo(&mut self, todo: &TodoList) {
        self.out
            .emit(json!({"event":"todo","tasks":todo.snapshot()}));
    }
    fn take_steering(&mut self) -> Vec<String> {
        self.steering
            .lock()
            .map(|mut q| std::mem::take(&mut q.pending))
            .unwrap_or_default()
    }
    fn pending_input(&mut self) -> bool {
        self.steering
            .lock()
            .is_ok_and(|queue| !queue.pending.is_empty())
    }
    fn policy_explanation(
        &mut self,
        call_id: &str,
        tool: &str,
        explanation: &crate::agent::safety::approval::PolicyExplanation,
    ) {
        self.out.emit(json!({"event":"policy_explanation", "call_id":call_id, "tool":tool, "explanation":explanation, "message":explanation.to_string()}));
    }
    fn approve(&mut self, tool: &str, summary: &str) -> Decision {
        self.request_approval(tool, summary, None, None, None)
    }
    fn approve_with_cancel(&mut self, tool: &str, summary: &str, cancel: &AtomicBool) -> Decision {
        self.request_approval(tool, summary, None, Some(cancel), None)
    }
    fn approve_call(
        &mut self,
        call_id: &str,
        tool: &str,
        summary: &str,
        cancel: Option<&AtomicBool>,
    ) -> Decision {
        let call_id = (!call_id.is_empty()).then_some(call_id);
        self.request_approval(tool, summary, call_id, cancel, None)
    }
    fn approve_call_with_preview(
        &mut self,
        call_id: &str,
        tool: &str,
        summary: &str,
        preview: &crate::agent::safety::approval::ApprovalPreview,
        cancel: Option<&AtomicBool>,
    ) -> Decision {
        let summary = preview.format_summary(summary);
        self.request_approval(
            tool,
            &summary,
            (!call_id.is_empty()).then_some(call_id),
            cancel,
            Some(preview),
        )
    }
    fn ask_questions(
        &mut self,
        request: &crate::agent::workflow::questions::QuestionRequest,
        cancel: &AtomicBool,
    ) -> crate::agent::workflow::questions::QuestionOutcome {
        use crate::agent::workflow::questions::{self, QuestionOutcome};
        if !self.out.mapping().is_ok_and(|output| output.acp.is_none()) {
            return if self.out.unavailable() {
                QuestionOutcome::Disconnected
            } else {
                QuestionOutcome::Unsupported("ACP custom question input was not negotiated; permission choices are not user answers. Ask is unsupported on this ACP connection.".into())
            };
        }
        if self.input_disconnected.load(Ordering::SeqCst) || self.out.unavailable() {
            return QuestionOutcome::Disconnected;
        }
        if cancel.load(Ordering::SeqCst) || self.interrupt.load(Ordering::SeqCst) {
            return QuestionOutcome::Cancelled;
        }
        if let Ok(mut pending) = self.pending_question.lock() {
            if pending.is_some() {
                return QuestionOutcome::Unsupported(
                    "another owner question is already pending".into(),
                );
            }
            *pending = Some(PendingQuestion {
                request: request.clone(),
                presented: false,
                deadline: None,
            });
        } else {
            return QuestionOutcome::Disconnected;
        }
        self.out.emit(json!({"event":"question","request":request,"presentation_ack_required":true,
            "capabilities":{"protocol":1,"multiple":true,"custom_input":true,"notes":true,"chat":true,"images":"explicit_user_paths","preview":"text"}}));
        let outcome = loop {
            if self.input_disconnected.load(Ordering::SeqCst) || self.out.unavailable() {
                break QuestionOutcome::Disconnected;
            }
            if cancel.load(Ordering::SeqCst) || self.interrupt.load(Ordering::SeqCst) {
                break QuestionOutcome::Cancelled;
            }
            let expired = match self.pending_question.lock() {
                Ok(mut pending) => {
                    let expired = pending.as_ref().is_some_and(|value| {
                        value.request.question_id == request.question_id
                            && value
                                .deadline
                                .is_some_and(|deadline| Instant::now() >= deadline)
                    });
                    if expired {
                        *pending = None;
                    }
                    expired
                }
                Err(_) => break QuestionOutcome::Disconnected,
            };
            if expired {
                break questions::expire(request, questions::empty_answers(request));
            }
            match self
                .question_answers
                .recv_timeout(Duration::from_millis(50))
            {
                Ok((id, outcome)) if id == request.question_id => break outcome,
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break QuestionOutcome::Disconnected,
            }
        };
        if let Ok(mut pending) = self.pending_question.lock()
            && pending
                .as_ref()
                .is_some_and(|value| value.request.question_id == request.question_id)
        {
            *pending = None;
        }
        self.out.emit(json!({"event":"question_closed","question_id":request.question_id,"generation":request.generation,"session_id":request.session_id,
            "outcome":match &outcome { QuestionOutcome::Answered(_) => "answered", QuestionOutcome::Chat => "chat", QuestionOutcome::Cancelled => "cancelled", QuestionOutcome::Disconnected => "disconnected", QuestionOutcome::Unsupported(_) => "unsupported" }}));
        outcome
    }
}

#[cfg(any(unix, test))]
fn read_request(
    reader: &mut impl BufRead,
) -> std::io::Result<Option<Result<Vec<u8>, &'static str>>> {
    read_request_limit(reader, MAX_REQUEST)
}
#[cfg(any(unix, test))]
fn read_request_limit(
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

fn read_request_limit_with<R: BufRead>(
    reader: &mut R,
    limit: usize,
    mut wait_readable: impl FnMut(&mut R) -> std::io::Result<()>,
) -> std::io::Result<Option<Result<Vec<u8>, &'static str>>> {
    let mut bytes = Vec::new();
    let mut oversized = false;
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
                Some(Err(if limit == MAX_REQUEST {
                    "RPC request exceeds 1 MiB"
                } else {
                    "ACP request exceeds 8 MiB"
                }))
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
                return Ok(Some(Err(if limit == MAX_REQUEST {
                    "RPC request exceeds 1 MiB"
                } else {
                    "ACP request exceeds 8 MiB"
                })));
            }
            bytes.pop();
            return Ok(Some(Ok(bytes)));
        }
    }
}

/// Healthy work has no artificial deadline. Only cancellation/connection teardown has this bound.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);
fn stop_owned_tasks(agent: &mut Agent<'_>, ui: &mut RpcUi) {
    let control = agent.live_task_control();
    for (id, running) in control.list() {
        if running {
            let _ = control.cancel(&id);
        }
    }
    let started = Instant::now();
    while control.list().iter().any(|(_, running)| *running) {
        agent.pump_subagents(ui);
        if started.elapsed() >= CLEANUP_TIMEOUT {
            eprintln!(
                "control cancellation did not settle within 10 seconds; terminating owned actor"
            );
            let _ = crate::flush_stdout_on_exit();
            std::process::exit(1);
        }
        thread::sleep(Duration::from_millis(20));
    }
    agent.pump_subagents(ui);
}

/// Worker-owned query projection. `state` and `messages` are kept apart so a `state` query is
/// answered without reading or cloning the message history.
struct QueryProjection {
    state: Value,
    messages: Value,
    evidence: diagnostics::EvidenceProjection,
    cursor: crate::storage::session::MessageCursor,
    tasks: Option<crate::agent::LiveTaskControl>,
    approval: Option<crate::config::types::LiveApproval>,
    turn_running: bool,
}

impl Default for QueryProjection {
    fn default() -> Self {
        Self {
            state: Value::Null,
            messages: json!([]),
            evidence: Default::default(),
            cursor: Default::default(),
            tasks: None,
            approval: None,
            turn_running: false,
        }
    }
}

/// Every discoverable slash command, with where its engine operation lives for an RPC client.
fn available_commands(layout: &Layout) -> Value {
    let mut commands: Vec<Value> = crate::app::discoverable_commands()
        .map(|(name, usage, description)| {
            let rpc = parity::parity(name).map(parity::Parity::json);
            json!({"name":name,"usage":usage,"description":description,"kind":"builtin","rpc":rpc})
        })
        .collect();
    // Custom and skill commands are prompt templates that `send` expands.
    commands.extend(crate::app::prompt_commands(layout).into_iter().map(
        |(name, usage, description, kind)| {
            json!({"name":name,"usage":usage,"description":description,"kind":kind,"rpc":{"surface":"method","method":"send"}})
        },
    ));
    json!({"commands":commands})
}

/// The single `state` projection, used by the worker's `state` arm and by the cached reader reply.
fn state_projection(agent: &Agent<'_>) -> Value {
    let (usage_total, usage_turn) = agent.usage();
    let workspace = agent.workspace();
    let mut current_model = models::current(agent.effective_config());
    current_model["context_window"] = json!(agent.context_window());
    current_model["resident"] = json!(agent.local_model_resident());
    if let Some(loaded) = agent.loaded_context_window() {
        current_model["loaded_context_window"] = json!(loaded);
    }
    if let Some(requested) = agent.effective_config().requested_context_window() {
        current_model["requested_context_window"] = json!(requested);
    }
    if let Some(bytes) = crate::llm::local_fit::cached_memory_bytes() {
        current_model["system_memory_bytes"] = json!(bytes);
    }
    json!({"session_id":agent.session().id(),"title":agent.session().title(),"tools":agent.tool_names(),
        "plan_mode":agent.plan_mode(),"approval":agent.approval(),"cost":agent.session_cost(),
        "working_modes":workflows::modes(agent),
        "cost_note":"observed priced session spend, not an invoice total; usage has explicit unknown-cost coverage",
        "observed_cost":usage_total.all.observed_cost_usd,"usage":{"total":usage_total,"turn":usage_turn},
        "metrics":agent.metrics(),"efficiency":agent.efficiency_report(),"speculation":agent.speculation_stats(),"tree":agent.session().execution_tree(),
        "workspace":{"root":workspace.root(),"dirs":workspace.additional_roots()},
        "current_model":current_model})
}

/// The schema clients generate bindings from: `docs/rpc-schema.json` as built into this engine.
const SCHEMA_JSON: &str = include_str!("../../../docs/rpc-schema.json");

fn schema_document() -> Result<Value> {
    serde_json::from_str(SCHEMA_JSON).context("embedded RPC schema is invalid")
}

fn changelog_result(params: &Value) -> Result<Value> {
    use crate::changelog;

    let args = match params {
        Value::Null => "",
        Value::Object(fields) if fields.is_empty() => "",
        Value::Object(fields) if fields.len() == 1 => fields
            .get("args")
            .and_then(Value::as_str)
            .ok_or_else(|| coded(ErrorCode::InvalidParams, "changelog expects an args string"))?,
        _ => {
            return Err(coded(
                ErrorCode::InvalidParams,
                "changelog expects an args string",
            ));
        }
    };
    let view =
        changelog::parse_view(args).map_err(|error| coded(ErrorCode::InvalidParams, error))?;
    let entries = changelog::parse(changelog::CHANGELOG);
    Ok(json!({"entries": changelog::select(&entries, view)}))
}

/// Native controller methods that never touch the agent: session administration, the offline
/// model listing, settings and the protocol schema. Reads run off the controller thread; writes
/// run on it, so a later request observes an earlier write. `current` is the active session and
/// model from the worker's cached projection. `config` is replaced when `apply_settings` rebuilds.
struct Admin {
    layout: Arc<std::sync::RwLock<Layout>>,
    config: Arc<std::sync::RwLock<Config>>,
    scan: Arc<models::ModelScan>,
    /// Command-line settings, kept when a method reads the saved configuration again.
    overlay: toml::Table,
}

impl Admin {
    fn layout(&self) -> Layout {
        self.layout
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn current(
        projection: &QueryProjection,
    ) -> (Option<String>, crate::llm::model_config::ModelSelection) {
        let state = &projection.state;
        let model = &state["current_model"];
        (
            state["session_id"].as_str().map(str::to_owned),
            crate::llm::model_config::ModelSelection {
                provider: model["provider"].as_str().unwrap_or_default().to_owned(),
                model: model["model_id"].as_str().unwrap_or_default().to_owned(),
                ..Default::default()
            },
        )
    }

    /// The configuration as saved now (with this launch's command-line settings), so a change
    /// saved by an earlier request is visible before `apply_settings`.
    fn saved_config(&self) -> Result<Config> {
        crate::config::settings_store::load_config(&self.layout(), &self.overlay)
            .map_err(|error| coded(ErrorCode::InvalidParams, error))
    }

    /// `runtime_update` `check`, run in its own bounded lane. The published configuration is the
    /// one the actor's agent was built from, so its sandbox gate matches the session's effective
    /// gate.
    /// `cancel` is the connection's token: closing the connection cancels the probe.
    fn runtime_check(
        &self,
        params: &Value,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Value> {
        let config = self
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        integrations::runtime_update(&self.layout(), &config, params, cancel)
    }

    fn verify_model_role(
        &self,
        params: &Value,
        current: crate::llm::model_config::ModelSelection,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Value> {
        let load = || {
            let layout = self.layout();
            let config = crate::config::settings_store::load_config(&layout, &self.overlay)
                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
            Ok((layout, config))
        };
        let (layout, config) = load()?;
        models::verify_role(&layout, &config, &current, &self.scan, params, cancel, load)
    }

    /// Only reads may run off the controller. Keep local settings and model-picker requests
    /// apart from provider probes and potentially long history, repository, and report reads.
    fn read_lane(method: &str, params: &Value) -> Option<read_jobs::ReadLane> {
        use read_jobs::ReadLane::{General, Settings};
        match method {
            "list_models" if params["refresh"] == true => Some(General),
            "list_models"
            | "image_settings"
            | "settings_schema"
            | "get_settings"
            | "get_default_thinking"
            | "list_checks"
            | "get_schema"
            | "list_hooks"
            | "ssh_hosts"
            | "computer_status" => Some(Settings),
            "list_sessions"
            | "resolve_session"
            | "search_sessions"
            | "session_messages"
            | "read_image_artifact"
            | "list_extensions"
            | "list_skills"
            | "code_history"
            | "stats"
            | "project_understanding"
            | "project_experience"
            | "doctor"
            | "list_worktrees"
            | "list_changes"
            | "commit_preview"
            | "import_candidates"
            | "get_available_commands"
            | "training_status" => Some(General),
            _ => None,
        }
    }

    fn handle(
        &self,
        method: &str,
        params: &Value,
        current: (Option<String>, crate::llm::model_config::ModelSelection),
    ) -> Result<Value> {
        let (session, model) = current;
        let config = self.config.read().unwrap_or_else(|p| p.into_inner());
        let layout = self.layout();
        match method {
            "list_sessions" => sessions::list(&layout, session.as_deref(), params),
            "resolve_session" => sessions::resolve(&layout, params),
            "search_sessions" => sessions::search(&layout, params),
            "session_messages" => sessions::messages(&layout, params),
            "read_image_artifact" => images::artifact(&layout.state_dir.join("artifacts"), params),
            "delete_session" => sessions::delete(&layout, session.as_deref(), params),
            "pin_session" => sessions::pin(&layout, params),
            "list_models" => {
                let inventory = models::inventory_opt_in(params)?;
                let provider = match params.get("provider").filter(|value| !value.is_null()) {
                    Some(value) => Some(
                        value
                            .as_str()
                            .filter(|provider| !provider.is_empty())
                            .context("provider must be a non-empty string")?,
                    ),
                    None => None,
                };
                let purpose = match params.get("purpose").filter(|value| !value.is_null()) {
                    None => None,
                    Some(value) => match value.as_str() {
                        Some("chat") => None,
                        Some("image") => Some(models::Purpose::Image),
                        Some("embedding") => Some(models::Purpose::Embedding),
                        Some("decision") => Some(models::Purpose::Decision),
                        _ => {
                            return Err(coded(
                                ErrorCode::InvalidParams,
                                "purpose must be \"chat\", \"image\", \"embedding\" or \"decision\"",
                            ));
                        }
                    },
                };
                let refresh = match params.get("refresh").filter(|value| !value.is_null()) {
                    None => false,
                    Some(value) => value.as_bool().ok_or_else(|| {
                        coded(ErrorCode::InvalidParams, "refresh must be a boolean")
                    })?,
                };
                // Reserve the scan under the config lock, but perform provider I/O outside it.
                let mut cfg = config.clone();
                let ticket = refresh.then(|| self.scan.begin());
                let previous = self.scan.snapshot();
                drop(config);
                if inventory {
                    cfg = self.saved_config()?;
                } else if (purpose.is_none() || purpose == Some(models::Purpose::Decision))
                    && provider.is_none_or(|p| p == "mlx")
                {
                    cfg.local_model_engines = self.saved_config()?.local_model_engines;
                }
                let (checked, discovered) = if let Some(ticket) = ticket {
                    let (checked, rows) = models::refresh_and_check(
                        &layout,
                        &cfg,
                        if inventory { None } else { purpose },
                        provider,
                    );
                    (Some(checked), Some(self.scan.publish(ticket, rows)?))
                } else {
                    (None, previous)
                };
                let models = if inventory {
                    let role = params["purpose"].as_str().map(|_| {
                        purpose.map_or(crate::llm::catalog::readiness::Role::Chat, Into::into)
                    });
                    let current = if model.provider.is_empty() {
                        cfg.selection()
                    } else {
                        model
                    };
                    models::inventory_list(&layout, &cfg, &current, provider, role, &self.scan)
                } else if let Some(purpose) = purpose {
                    models::role_list(
                        &cfg,
                        &layout.user_dir,
                        provider,
                        purpose,
                        discovered.as_deref(),
                    )
                } else {
                    let current = if model.provider.is_empty() {
                        cfg.selection()
                    } else {
                        model
                    };
                    models::chat_list(
                        &cfg,
                        &current,
                        &layout.user_dir,
                        provider,
                        discovered.as_deref(),
                    )
                };
                let mut reply = json!({"models": models});
                if inventory {
                    reply["inventory_version"] = json!(dial_protocol::MODEL_INVENTORY_VERSION);
                }
                if let Some(checked) = checked {
                    reply["checked"] = checked;
                }
                Ok(reply)
            }
            "set_role_model" => {
                let discovered = self.scan.snapshot();
                if models::inventory_opt_in(params)? {
                    drop(config);
                    models::set_role_model_for_scan(
                        &layout,
                        &self.saved_config()?,
                        params,
                        discovered.as_deref(),
                        Some(&self.scan),
                    )
                } else {
                    models::set_role_model(&layout, &config, params, discovered.as_deref())
                }
            }
            "image_settings" => {
                drop(config);
                Ok(images::settings(&self.saved_config()?))
            }
            "delete_local_model" => {
                drop(config);
                let in_use = crate::llm::catalog::models_in_use_with_current(
                    &self.saved_config()?,
                    Some(&model),
                );
                let result = models::delete_local(params, &in_use)?;
                if result["deleted"] == true {
                    self.scan.reset();
                }
                Ok(result)
            }
            "settings_schema" => Ok(settings::schema()),
            "get_settings" => settings::get(&layout, params),
            "get_default_thinking" => settings::default_thinking(&layout, params, false),
            "set_default_thinking" => settings::default_thinking(&layout, params, true),
            "set_setting" => settings::set(&layout, params),
            "set_settings" => settings::set_many(&layout, params),
            "reset_setting" => settings::reset(&layout, params),
            "list_extensions" => {
                drop(config);
                Ok(extensions::list(&layout, &self.saved_config()?))
            }
            "get_schema" => schema_document(),
            "list_checks" => Ok(checks::list(&config)),
            "add_check" => checks::add(&layout, params),
            "remove_check" => checks::remove(&layout, params),
            "list_skills" => skills::list(&layout, &config.skills.registries, params),
            "code_history" => reports::code_history(&layout, &config, params),
            "stats" => reports::stats(&layout, params),
            "project_understanding" => reports::understanding(&layout, params),
            "project_experience" => reports::experience(&layout, params),
            "doctor" => integrations::doctor(&layout, self.saved_config().ok().as_ref(), params),
            // Saved, not running, configuration: an edit made with `set_setting` shows at once.
            "list_hooks" => integrations::hooks(&self.saved_config()?),
            "ssh_hosts" => integrations::ssh_hosts(&self.saved_config()?),
            "list_worktrees" => integrations::worktrees(&layout.project_root),
            "list_changes" => integrations::changes(&layout.project_root, params),
            "commit_preview" => {
                integrations::commit_preview(&layout, &self.saved_config()?, params)
            }
            "import_candidates" => integrations::import_candidates(&layout, params),
            "import_session" => integrations::import_session(&layout, params),
            "computer_status" => Ok(integrations::computer_status(&self.saved_config()?)),
            "get_available_commands" => Ok(available_commands(&layout)),
            "training_status" => training::status(&layout, &config, params),
            _ => Err(unknown_method()),
        }
    }
}

fn query_snapshot(agent: &Agent<'_>, projection: &mut QueryProjection) {
    projection.state = state_projection(agent);
    projection.tasks = Some(agent.live_task_control());
    projection.approval = Some(agent.live_approval());
    projection.evidence = diagnostics::snapshot(agent);
    refresh_messages(agent.session(), projection);
}

/// History for clients is the active branch's conversation as it happened, not the model's
/// compacted view: compaction summaries and carried context never replace what the user said.
fn refresh_messages(session: &Session, projection: &mut QueryProjection) {
    let delta = session.client_message_delta(&mut projection.cursor);
    let messages = projection
        .messages
        .as_array_mut()
        .expect("message projection is an array");
    if delta.reset {
        messages.clear();
    }
    messages.extend(
        delta
            .messages
            .into_iter()
            .map(|message| message.into_owned()),
    );
}

/// Reply to a `state` query: the cached projection plus the live busy flag. Never includes messages.
fn state_reply(projection: &QueryProjection, busy: bool) -> Result<Value> {
    anyhow::ensure!(
        projection.state.is_object(),
        "RPC state snapshot is unavailable"
    );
    let mut state = projection.state.clone();
    state["busy"] = json!(busy);
    if let Some(approval) = &projection.approval {
        state["approval"] = json!(approval.get());
    }
    Ok(state)
}

/// Reply to `get_modes` from the cached state projection without taking the actor's busy slot.
fn modes_reply(projection: &QueryProjection) -> Result<Value> {
    let modes = &projection.state["working_modes"];
    anyhow::ensure!(modes.is_object(), "RPC state snapshot is unavailable");
    Ok(modes.clone())
}

/// Reply to `goal { action: "get" }` from the cached state projection without taking the busy slot.
fn goal_get_reply(projection: &QueryProjection) -> Result<Value> {
    let goal = &projection.state["working_modes"]["modes"]["goal"];
    anyhow::ensure!(goal.is_object(), "RPC state snapshot is unavailable");
    Ok(json!({ "goal": goal.clone() }))
}

/// Page the cached history without copying unrelated messages. Invalid cursors must not silently
/// restart pagination: clients otherwise cannot distinguish a malformed request from the first page.
fn messages_page(messages: &[Value], params: &Value) -> Result<Value> {
    anyhow::ensure!(
        params.is_null() || params.is_object(),
        "params must be an object"
    );
    let offset = match params.get("offset").filter(|value| !value.is_null()) {
        Some(value) => usize::try_from(
            value
                .as_u64()
                .context("offset must be an unsigned integer")?,
        )
        .context("message offset cannot be represented on this platform")?,
        None => match params.get("cursor").filter(|value| !value.is_null()) {
            Some(value) => value
                .as_str()
                .context("cursor must be a string")?
                .parse::<usize>()
                .context("invalid message cursor")?,
            None => 0,
        },
    };
    let limit = match params.get("limit").filter(|value| !value.is_null()) {
        Some(value) => value
            .as_u64()
            .context("limit must be an unsigned integer")?,
        None => MESSAGES_PAGE_DEFAULT,
    }
    .clamp(1, MESSAGES_PAGE_MAX) as usize;
    anyhow::ensure!(offset <= messages.len(), "message offset is past the end");
    let mut page = Vec::new();
    let mut bytes = 0;
    let mut end = offset;
    while end < messages.len() && page.len() < limit {
        let record = &messages[end];
        let Some(size) = live_snapshot::serialized_within(record, MESSAGE_RECORD_MAX_BYTES) else {
            // Never clipped or replaced by a stand-in: a record that cannot fit one frame is refused
            // by name. A page that already has records ends before it, so the refusal comes only
            // from the request whose first record it is.
            if page.is_empty() {
                return Err(coded(
                    ErrorCode::Refused,
                    format!(
                        "message {end} is larger than the {MESSAGE_RECORD_MAX_BYTES}-byte frame limit and cannot be paged; history was not truncated. To get its exact stored bytes, call session_diagnostic with action \"dump_all\" for this session: it writes a private archive of the raw journal, which can contain secrets, so do not share it blindly"
                    ),
                ));
            }
            break;
        };
        if !page.is_empty() && bytes + size > MESSAGES_PAGE_BYTES {
            break;
        }
        bytes += size;
        page.push(record.clone());
        end += 1;
    }
    Ok(
        json!({"messages":page,"offset":offset,"total":messages.len(),
        "next_offset":(end < messages.len()).then_some(end)}),
    )
}

/// Typed `notice` event. `text` stays the authoritative plain notice; `kind`, `lane`, `tokens`
/// and `detail` (structured facts, only when the engine has them) are additive.
pub(crate) fn typed_notice(event: &crate::agent::ui::ui_event::UiEvent) -> Value {
    let mut value = json!({"event":"notice","message":event.text,"kind":event.kind,"lane":event.kind.lane(),"tokens":event.tokens});
    if let Some(detail) = &event.detail {
        value["detail"] = json!(detail);
    }
    value
}
/// Call-correlated `tool_output`: `call_id` names the model call whose row the delta belongs to.
/// `name` stays for clients that predate ids.
pub(crate) fn tool_output_event(call_id: &str, name: &str, text: &str) -> Value {
    json!({"event":"tool_output","call_id":call_id,"name":name,"delta":text})
}
/// Latest live status snapshot of one running call; each event replaces the previous one.
pub(crate) fn tool_progress_event(call_id: &str, name: &str, text: &str) -> Value {
    json!({"event":"tool_progress","call_id":call_id,"name":name,"text":text})
}
/// Live voice state of one control connection. `speech` cancels the reply being read aloud.
#[derive(Default)]
struct LiveState {
    session: Option<crate::voice::live::LiveSession>,
    speech: Option<Arc<AtomicBool>>,
}

fn live_state(live: &Mutex<LiveState>) -> std::sync::MutexGuard<'_, LiveState> {
    live.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Cancels the reply being read aloud, if any.
fn stop_speech(state: &mut LiveState) {
    if let Some(cancel) = state.speech.take() {
        cancel.store(true, Ordering::SeqCst);
    }
}

/// Reads a finished reply aloud on a detached thread while a live session is active and unmuted.
/// `live_speech` events bracket playback (`speaking` true, then false however it ends), so a
/// hands-free client knows when to listen again. Playback failures are reported as `live_error`.
fn speak_reply(live: &Mutex<LiveState>, out: &Sender, text: &str) {
    let mut state = live_state(live);
    stop_speech(&mut state);
    let Some(session) = state.session.clone() else {
        return;
    };
    if session.is_muted() {
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    state.speech = Some(cancel.clone());
    drop(state);
    let text = text.to_owned();
    let out = out.clone();
    thread::spawn(move || {
        read_aloud(&session, &text, &cancel, |event| {
            out.emit(event);
        });
    });
}

/// Reads `text` aloud, bracketed by `live_speech` events; a failure follows as `live_error`.
fn read_aloud(
    session: &crate::voice::live::LiveSession,
    text: &str,
    cancel: &Arc<AtomicBool>,
    emit: impl Fn(Value),
) {
    emit(json!({"event":"live_speech","speaking":true}));
    let result = session.speak(text, cancel);
    emit(json!({"event":"live_speech","speaking":false,"cancelled":cancel.load(Ordering::SeqCst)}));
    if let Err(error) = result {
        emit(json!({"event":"live_error","message":format!("{error:#}")}));
    }
}

/// Run a persistent agent. Control requests received during inference can abort, steer or approve.
pub fn run(layout: Layout, config: Config) -> Result<()> {
    run_with_launch(layout, config, crate::agent::modes::Launch::default())
}
/// Run with process-scoped CLI restrictions, validated after provider registration.
pub fn run_with_launch(
    layout: Layout,
    config: Config,
    launch: crate::agent::modes::Launch,
) -> Result<()> {
    run_with_overlay(layout, config, launch, toml::Table::new())
}
/// [`run_with_launch`] keeping the command-line settings `overlay`, so `apply_settings` reloads
/// the saved settings with the same flags the process was launched with.
pub fn run_with_overlay(
    layout: Layout,
    config: Config,
    launch: crate::agent::modes::Launch,
    overlay: toml::Table,
) -> Result<()> {
    run_control(layout, config, false, launch, overlay)
}
pub(crate) fn run_acp(
    layout: Layout,
    config: Config,
    launch: crate::agent::modes::Launch,
) -> Result<()> {
    run_control(layout, config, true, launch, toml::Table::new())
}
fn run_control(
    layout: Layout,
    config: Config,
    acp: bool,
    launch: crate::agent::modes::Launch,
    overlay: toml::Table,
) -> Result<()> {
    // Native clients can sign in and select their first model over this connection.
    if acp {
        config.require_model()?;
    }
    layout.ensure_project_outside_storage()?;
    let interrupt = Arc::new(AtomicBool::new(false));
    let mut writer =
        crate::output::StdoutWriter::new().context("opening nonblocking control stdout")?;
    writer.set_interrupt(interrupt.clone());
    let out = Sender {
        output: Arc::new(Mutex::new(Output {
            acp: acp.then(|| crate::acp::Adapter::new(layout.clone())),
            protocol: DEFAULT_PROTOCOL_VERSION,
            interactive: false,
            tree_events: true,
            envelope: Envelope::default(),
        })),
        writer,
        failed: Arc::new(AtomicBool::new(false)),
        failure: Arc::new(OnceLock::new()),
    };
    let busy = Arc::new(AtomicBool::new(false));
    let prompt_queued = Arc::new(AtomicBool::new(false));
    let closing = Arc::new(AtomicBool::new(false));
    let steering = Arc::new(Mutex::new(Steering::default()));
    let (commands, rx) = mpsc::sync_channel::<Value>(8);
    let (approval_tx, approval_rx) = mpsc::channel();
    let pending_approval = Arc::new(Mutex::new(None::<String>));
    let worker_pending = pending_approval.clone();
    let host_bridge = Arc::new(host_tools::HostBridge::default());
    let worker_host = host_bridge.clone();
    let uris = Arc::new(host_uris::HostUris::default());
    let worker_uris = uris.clone();
    let fs_calls = Arc::new(client_fs::ClientFsCalls::default());
    let worker_fs = fs_calls.clone();
    let auth_state = Arc::new(auth::AuthState::default());
    let auth_dir = layout.user_dir.clone();
    let (question_tx, question_rx) = mpsc::channel();
    let pending_question = Arc::new(Mutex::new(None::<PendingQuestion>));
    let worker_questions = pending_question.clone();
    let input_disconnected = Arc::new(AtomicBool::new(false));
    let query_cache = Arc::new(Mutex::new(QueryProjection::default()));
    let worker_query_cache = query_cache.clone();
    let worker_disconnected = input_disconnected.clone();
    let (control_tx, control_rx) = mpsc::sync_channel(1);
    let live: Arc<Mutex<LiveState>> = Arc::new(Mutex::new(LiveState::default()));
    let peers = Arc::new(peers::PeerControl::default());
    let sides = Arc::new(side_control::SideControl::default());
    let worker_live = live.clone();
    let worker_out = out.clone();
    let flag = interrupt.clone();
    let wrap_up = Arc::new(AtomicBool::new(false));
    let worker_wrap_up = wrap_up.clone();
    let active = busy.clone();
    let worker_closing = closing.clone();
    let worker_prompt_queued = prompt_queued.clone();
    let admin_config = Arc::new(std::sync::RwLock::new(config.clone()));
    let admin_layout = Arc::new(std::sync::RwLock::new(layout.clone()));
    let admin = Arc::new(Admin {
        layout: admin_layout.clone(),
        config: admin_config.clone(),
        scan: Default::default(),
        overlay: overlay.clone(),
    });
    let read_jobs = read_jobs::ReadJobs::new();
    let extension_jobs = Arc::new(extensions::ExtensionJobs::default());
    let skill_jobs = Arc::new(skills::SkillJobs::default());
    let queue = steering.clone();
    let actor = actor::Actor {
        layout,
        config,
        overlay,
        acp,
        launch,
        rx,
        approval_rx,
        question_rx,
        control_tx,
        worker_out,
        flag,
        wrap_up: worker_wrap_up,
        active,
        worker_closing,
        worker_prompt_queued,
        worker_pending,
        worker_host,
        worker_uris,
        worker_questions,
        worker_disconnected,
        worker_query_cache,
        worker_live,
        queue,
        admin_config,
        scan: admin.scan.clone(),
        admin_layout,
        worker_fs,
        peers: peers.clone(),
        sides: sides.clone(),
    };
    let worker = actor.spawn().context("start RPC actor")?;
    let (mut task_control, mut maintenance_control, mut background) = match control_rx.recv() {
        Ok(controls) => controls,
        Err(_) => {
            // The actor may fail before publishing its controls. Preserve that cause instead
            // of replacing it with a closed-channel error (and dropping its fatal event).
            return match worker.join() {
                Ok(Err(error)) => Err(error.context("RPC initialization failed")),
                Ok(Ok(())) => Err(anyhow::anyhow!("RPC actor ended before initialization")),
                Err(_) => Err(anyhow::anyhow!("RPC worker panicked during initialization")),
            };
        }
    };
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
            let line = if acp {
                read_request_limit(&mut input, MAX_ACP_REQUEST)
            } else {
                read_request(&mut input)
            };
            #[cfg(windows)]
            let line = read_request_limit_with(&mut input, request_limit(acp), |input| {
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
    let input_result = (|| -> Result<()> {
        let mut cancelling = None::<Instant>;
        // A connection begins outside a room; publish transitions, not a spurious idle event.
        let mut collaboration_state = json!({"role":"none","joining":false});
        loop {
            if out.unavailable() || worker.is_finished() {
                break;
            }
            // `apply_settings` rebuilds the agent and publishes its controls before it replies.
            while let Ok((tasks, maintenance, jobs)) = control_rx.try_recv() {
                (task_control, maintenance_control, background) = (tasks, maintenance, jobs);
            }
            if !acp {
                sides.poll(&out)?;
                let mut state = crate::collab::room::status();
                let notices = state
                    .as_object_mut()
                    .and_then(|state| state.remove("notices"))
                    .unwrap_or_else(|| json!([]));
                if state != collaboration_state
                    || notices.as_array().is_some_and(|notes| !notes.is_empty())
                {
                    out.emit(json!({"event":"collaboration_state","room":state,"notices":notices}));
                    collaboration_state = state;
                }
                if collaboration::hosting::take_abort() {
                    maintenance_control.cancel();
                    interrupt.store(true, Ordering::SeqCst);
                    for (job, running) in task_control.list() {
                        if running {
                            let _ = task_control.cancel(&job);
                        }
                    }
                    if let Ok(mut pending) = pending_approval.lock() {
                        *pending = None;
                    }
                    if let Ok(mut pending) = pending_question.lock() {
                        *pending = None;
                    }
                    cancelling = Some(Instant::now());
                }
                // The controller is the one turn-admission owner. Keep guest prompts queued
                // in their bounded host owner while busy, then use the ordinary actor channel.
                if busy
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    if let Some(text) = collaboration::hosting::take_prompt() {
                        prompt_queued.store(true, Ordering::SeqCst);
                        maintenance_control.note_input();
                        interrupt.store(false, Ordering::SeqCst);
                        if commands.send(json!({"method":"send","params":{"text":text},"_collaboration":true})).is_err() {
                            prompt_queued.store(false, Ordering::SeqCst);
                            busy.store(false, Ordering::SeqCst);
                            break;
                        }
                    } else {
                        busy.store(false, Ordering::SeqCst);
                    }
                }
            }
            if let Some(started) = cancelling {
                if !busy.load(Ordering::SeqCst)
                    && !task_control.list().iter().any(|(_, running)| *running)
                {
                    cancelling = None;
                } else if started.elapsed() >= CLEANUP_TIMEOUT {
                    anyhow::bail!("control cancellation did not settle within 10 seconds");
                }
            }
            let line = match input_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Ok(Some(line))) => line,
                Ok(Ok(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Err(e)) => return Err(e.into()),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            };
            if out.unavailable() {
                break;
            }
            let line = match line {
                Ok(line) => line,
                Err(message) => {
                    out.protocol_error(message, false);
                    continue;
                }
            };
            if line.is_empty() {
                continue;
            }
            let wire: Value = match serde_json::from_slice(&line) {
                Ok(v) => v,
                Err(e) => {
                    out.protocol_error(&e.to_string(), true);
                    continue;
                }
            };
            let Some(mut request) = out.receive(wire)? else {
                continue;
            };
            // Only the controller may create an uncorrelated hosted turn. Wire clients cannot
            // suppress their own replies by forging this internal routing marker.
            if let Some(fields) = request.as_object_mut() {
                fields.remove("_collaboration");
            }
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            match request["method"].as_str().unwrap_or("") {
                "collaboration_status" if !acp => {
                    out.result(&id, collaboration::status(&admin.layout()));
                }
                "collaboration_leave" if !acp => {
                    out.result(&id, collaboration::leave());
                }
                "collaboration_answer" if !acp => {
                    out.result(&id, collaboration::answer(&request["params"]));
                }
                "collaboration_stop" if !acp => {
                    out.result(&id, collaboration::hosting::stop());
                }
                "collaboration_invite" if !acp => {
                    out.result(&id, collaboration::hosting::invite(&request["params"]));
                }
                "list_peers" if !acp => {
                    out.result(&id, peers.list(&request["params"]));
                }
                "send_attached_prompt" if !acp => {
                    #[derive(serde::Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct AttachedPrompt {
                        session_id: String,
                        text: String,
                    }
                    let result =
                        serde_json::from_value::<AttachedPrompt>(request["params"].clone())
                            .map_err(|error| coded(ErrorCode::InvalidParams, error))
                            .and_then(|args| {
                                crate::cli::watch::attachment::Endpoint::queue(
                                    &admin.layout(),
                                    &args.session_id,
                                    &args.text,
                                )
                                .map_err(|error| coded(ErrorCode::Refused, error))?;
                                Ok(json!({"queued":true,"session_id":args.session_id}))
                            });
                    out.result(&id, result);
                }
                "send_peer_message" if !acp => {
                    out.result(&id, peers.send(&request["params"]));
                }
                "side_thread" if !acp => {
                    out.result(&id, sides.handle(&request["params"]));
                }
                "state" | "messages" | "messages_page" | "list_dirs" => {
                    let result = (|| -> Result<Value> {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        match request["method"].as_str().unwrap_or("") {
                            "state" => {
                                let mut state =
                                    state_reply(&projection, busy.load(Ordering::SeqCst))?;
                                let output = out.mapping()?;
                                state["live"] = output.envelope.live.snapshot(
                                    output.envelope.session_id.as_deref(),
                                    output.envelope.seq,
                                );
                                Ok(state)
                            }
                            "messages" => Ok(json!({"messages":projection.messages.clone()})),
                            "list_dirs" => Ok(projection.state["workspace"].clone()),
                            _ => messages_page(
                                projection
                                    .messages
                                    .as_array()
                                    .context("RPC message snapshot is unavailable")?,
                                &request["params"],
                            )
                            .map_err(|error| {
                                match error.downcast_ref::<RequestError>() {
                                    Some(_) => error,
                                    None => coded(ErrorCode::InvalidParams, error),
                                }
                            }),
                        }
                    })();
                    out.result(&id, result);
                }
                "get_modes" if !acp => {
                    let result = {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        modes_reply(&projection)
                    };
                    out.result(&id, result);
                }
                "goal" if !acp && workflows::is_goal_get(&request["params"]) => {
                    let result = {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        goal_get_reply(&projection)
                    };
                    out.result(&id, result);
                }
                "evidence" if !acp && diagnostics::is_cached_action(&request["params"]) => {
                    let result = {
                        let projection = query_cache.lock().unwrap_or_else(|p| p.into_inner());
                        diagnostics::cached(&projection.evidence, &request["params"])
                    };
                    out.result(&id, result);
                }
                "abort" => {
                    if !acp && let Some(result) = collaboration::abort() {
                        out.result(&id, result);
                        continue;
                    }
                    maintenance_control.cancel();
                    interrupt.store(true, Ordering::SeqCst);
                    for (job, running) in task_control.list() {
                        if running {
                            let _ = task_control.cancel(&job);
                        }
                    }
                    if let Ok(mut pending) = pending_approval.lock() {
                        *pending = None;
                    }
                    if let Ok(mut pending) = pending_question.lock() {
                        *pending = None;
                    }
                    if acp
                        && busy
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                        && commands
                            .send(json!({"id":null,"method":"_cancel","params":{"_acp":true}}))
                            .is_err()
                    {
                        break;
                    }
                    cancelling = Some(Instant::now());
                    out.result(&id, Ok(json!({"requested":true})));
                }
                "wrap_up_thinking" => {
                    let active = busy.load(Ordering::SeqCst);
                    if active {
                        wrap_up.store(true, Ordering::SeqCst);
                    }
                    out.result(&id, Ok(json!({"accepted": active})));
                }
                "steer" => {
                    if !acp && let Some(result) = collaboration::prompt("send", &request["params"])
                    {
                        out.result(&id, result);
                        continue;
                    }
                    let result = (|| -> Result<Value> {
                        let text = request["params"]["text"].as_str().ok_or_else(|| {
                            coded(ErrorCode::InvalidParams, "steer requires params.text")
                        })?;
                        let mut q = steering
                            .lock()
                            .map_err(|_| anyhow::anyhow!("steering unavailable"))?;
                        q.enqueue(text, request["params"]["session_id"].as_str())?;
                        maintenance_control.note_input();
                        Ok(json!({"queued":true}))
                    })();
                    out.result(&id, result);
                }
                "question_presented" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "ACP custom question input is not negotiated");
                        let correlation: crate::agent::workflow::questions::Correlation =
                            serde_json::from_value(request["params"].clone())
                                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
                        let mut pending = pending_question
                            .lock()
                            .map_err(|_| anyhow::anyhow!("question owner unavailable"))?;
                        let question = pending.as_mut().ok_or_else(|| {
                            coded(ErrorCode::NotPending, "no question is currently pending")
                        })?;
                        if !correlation.matches(&question.request) {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "question id, generation or session does not match the pending question",
                            ));
                        }
                        if question.presented {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "question presentation was already acknowledged",
                            ));
                        }
                        question.deadline = if question.request.timeout_seconds == 0 {
                            None
                        } else {
                            Some(Instant::now().checked_add(Duration::from_secs(question.request.timeout_seconds)).context("configured ask timeout cannot be represented by the presentation clock")?)
                        };
                        question.presented = true;
                        Ok(json!({"presented":true}))
                    })();
                    out.result(&id, result);
                }
                "question_answer" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "ACP custom question input is not negotiated");
                        let submission: crate::agent::workflow::questions::Submission =
                            serde_json::from_value(request["params"].clone())
                                .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
                        let correlation = submission.correlation();
                        let question = {
                            let pending = pending_question
                                .lock()
                                .map_err(|_| anyhow::anyhow!("question owner unavailable"))?;
                            let question = pending.as_ref().ok_or_else(|| {
                                coded(ErrorCode::NotPending, "no question is currently pending")
                            })?;
                            if !correlation.matches(&question.request) {
                                return Err(coded(
                                    ErrorCode::NotPending,
                                    "question id, generation or session does not match the pending question",
                                ));
                            }
                            if !question.presented {
                                return Err(coded(
                                    ErrorCode::NotPending,
                                    "acknowledge actual question presentation before answering",
                                ));
                            }
                            if question
                                .deadline
                                .is_some_and(|deadline| Instant::now() >= deadline)
                            {
                                return Err(coded(
                                    ErrorCode::NotPending,
                                    "question presentation deadline expired",
                                ));
                            }
                            question.request.clone()
                        };
                        let outcome = submission
                            .outcome(&question, &admin.layout().project_root)
                            .map_err(|error| coded(ErrorCode::InvalidParams, error))?;
                        let mut pending = pending_question
                            .lock()
                            .map_err(|_| anyhow::anyhow!("question owner unavailable"))?;
                        let current = pending.as_ref().ok_or_else(|| {
                            coded(ErrorCode::NotPending, "question is no longer pending")
                        })?;
                        if !correlation.matches(&current.request) {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "stale or replayed question answer",
                            ));
                        }
                        if current
                            .deadline
                            .is_some_and(|deadline| Instant::now() >= deadline)
                        {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "question presentation deadline expired",
                            ));
                        }
                        question_tx.send((question.question_id, outcome))?;
                        *pending = None;
                        maintenance_control.note_input();
                        Ok(json!({"received":true}))
                    })();
                    out.result(&id, result);
                }
                "approve" => {
                    let result = (|| -> Result<Value> {
                        let approval_id =
                            request["params"]["approval_id"].as_str().ok_or_else(|| {
                                coded(ErrorCode::InvalidParams, "approval_id required")
                            })?;
                        let decision = match request["params"]["decision"].as_str() {
                            Some("allow") => Decision::Allow,
                            Some("always") => Decision::AllowAlways,
                            Some("project") => Decision::AllowProject,
                            Some("deny") => Decision::Deny,
                            _ => {
                                return Err(coded(
                                    ErrorCode::InvalidParams,
                                    "decision must be allow, always, project or deny",
                                ));
                            }
                        };
                        let mut pending = pending_approval
                            .lock()
                            .map_err(|_| anyhow::anyhow!("approval unavailable"))?;
                        if pending.as_deref() != Some(approval_id) {
                            return Err(coded(
                                ErrorCode::NotPending,
                                "approval id is not currently pending",
                            ));
                        }
                        *pending = None;
                        approval_tx.send((approval_id.to_owned(), decision))?;
                        Ok(json!({"received":true}))
                    })();
                    out.result(&id, result);
                }
                "auth_providers" => {
                    let result = (|| -> Result<Value> {
                        auth::ensure_v2(&out)?;
                        Ok(auth::providers(
                            &auth_dir,
                            admin.saved_config().ok().as_ref(),
                        ))
                    })();
                    out.result(&id, result);
                }
                "auth_accounts" => {
                    let result = (|| -> Result<Value> {
                        auth::ensure_v2(&out)?;
                        auth::accounts(&auth_dir, &request["params"])
                    })();
                    out.result(&id, result);
                }
                "usage" if !acp => {
                    // Each signed-in provider is asked over the network; answer off the
                    // controller so other requests keep flowing. The connection's cancel token
                    // reaches the fetch, and its answer is dropped if the connection ends first.
                    let (reply, answer_id, dir) = (out.clone(), id.clone(), auth_dir.clone());
                    if let Err(error) = read_jobs.spawn(
                        read_jobs::ReadLane::General,
                        move |cancel| {
                            let outcomes = crate::llm::usage_report::fetch_all(&dir, &cancel);
                            Ok(crate::llm::usage_report::outcomes_json(&outcomes))
                        },
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "share_session" if !acp => {
                    let (admin, reply, answer_id, params) = (
                        admin.clone(),
                        out.clone(),
                        id.clone(),
                        request["params"].clone(),
                    );
                    if let Err(error) = read_jobs.spawn(
                        read_jobs::ReadLane::General,
                        move |_| {
                            let layout = admin.layout();
                            let config = admin.saved_config()?;
                            integrations::share_session(&layout, &config, &params)
                        },
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "login" => {
                    let result = auth::ensure_v2(&out).and_then(|()| {
                        auth::start_login(
                            &auth_state,
                            &out,
                            &auth_dir,
                            || admin.saved_config(),
                            &id,
                            &request["params"],
                        )
                    });
                    if let Err(error) = result {
                        out.result(&id, Err(error));
                    }
                }
                "auth_code" => {
                    let result = (|| -> Result<Value> {
                        auth::ensure_v2(&out)?;
                        auth::submit_code(&auth_state, &request["params"])
                    })();
                    out.result(&id, result);
                }
                "auth_cancel" => {
                    let result = (|| -> Result<Value> {
                        auth::ensure_v2(&out)?;
                        auth::cancel_login(&auth_state, &request["params"])
                    })();
                    out.result(&id, result);
                }
                "remove_api_key" => {
                    let result = auth::ensure_v2(&out).and_then(|()| {
                        auth::remove_api_key(
                            &auth_state,
                            &auth_dir,
                            || admin.saved_config(),
                            &request["params"],
                        )
                    });
                    out.result(&id, result);
                }
                "logout" => {
                    let result = (|| -> Result<Value> {
                        auth::ensure_v2(&out)?;
                        auth::logout(&auth_state, &auth_dir, &request["params"])
                    })();
                    out.result(&id, result);
                }
                "_fs_result" if acp => {
                    // Relayed by the ACP adapter from the client's response to an `fs/*` request;
                    // a stale or unknown call is dropped, since it has no response slot.
                    let params = &request["params"];
                    if let (Some(call_id), Some(output)) =
                        (params["call_id"].as_str(), params["output"].as_str())
                    {
                        let is_error = params["is_error"].as_bool().unwrap_or(true);
                        let _ = fs_calls.complete(call_id, output.to_owned(), is_error);
                    }
                }
                "host_uri_result" => {
                    let result = (|| -> Result<Value> {
                        let call_id = request["params"]["call_id"]
                            .as_str()
                            .context("call_id required")?;
                        let output = request["params"]["output"]
                            .as_str()
                            .context("output must be a string")?;
                        let is_error = request["params"]["is_error"].as_bool().unwrap_or(false);
                        uris.complete(call_id, output.to_owned(), is_error)?;
                        Ok(json!({"received":true}))
                    })();
                    out.result(&id, result);
                }
                "host_tool_result" => {
                    let result = (|| -> Result<Value> {
                        let (call_id, answer) = host_tools::parse_result(&request["params"])
                            .map_err(|error| {
                                coded(ErrorCode::InvalidParams, format!("{error:#}"))
                            })?;
                        host_bridge.answer(call_id, answer)?;
                        Ok(json!({"received":true}))
                    })();
                    out.result(&id, result);
                }
                "hello" => {
                    let result = (|| -> Result<Value> {
                        let requested =
                            request["params"]["protocol_version"]
                                .as_u64()
                                .ok_or_else(|| {
                                    coded(ErrorCode::InvalidParams, "protocol_version required")
                                })?;
                        let interactive = hello_flag(&request["params"], "interactive", false)?;
                        let tree_events = hello_flag(&request["params"], "tree_events", true)?;
                        let version = negotiated_version(requested)?;
                        out.negotiate(version, interactive && !acp, tree_events)?;
                        Ok(
                            json!({"protocol_version":version,"supported_protocol_versions":SUPPORTED_PROTOCOL_VERSIONS,"interactive":interactive && !acp,"tree_events":tree_events}),
                        )
                    })();
                    out.result(&id, result);
                }
                "shutdown" => {
                    maintenance_control.cancel();
                    interrupt.store(true, Ordering::SeqCst);
                    if let Ok(mut pending) = pending_question.lock() {
                        *pending = None;
                    }
                    out.result(&id, Ok(json!({"closing":true})));
                    break;
                }
                "task_cancel" => {
                    let result = (|| -> Result<Value> {
                        let task_id = request["params"]["id"]
                            .as_str()
                            .context("task id required")?;
                        let result = task_control.cancel(task_id)?;
                        if let Ok(mut pending) = pending_question.lock()
                            && pending.as_ref().is_some_and(|question| {
                                question.request.owner_task_id.as_deref() == Some(task_id)
                            })
                        {
                            *pending = None;
                        }
                        Ok(result)
                    })();
                    out.result(&id, result);
                }
                "task_message" => {
                    let result = (|| -> Result<Value> {
                        let job = request["params"]["id"]
                            .as_str()
                            .context("task id required")?;
                        let text = request["params"]["text"]
                            .as_str()
                            .context("text required")?;
                        task_control.send(job, text)
                    })();
                    out.result(&id, result);
                }
                "live_start" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "live voice is not available over ACP");
                        // Voice settings can be saved in a different Desktop tab/engine.
                        let voice_env = crate::voice::VoiceEnv::from_config(&admin.saved_config()?);
                        let session = crate::voice::live::start(
                            &voice_env,
                            request["params"]["voice"].as_str(),
                            request["params"]["instructions"].as_str(),
                        )?;
                        let info =
                            json!({"live":true,"voice":session.voice(),"muted":session.is_muted()});
                        let mut state = live_state(&live);
                        stop_speech(&mut state);
                        state.session = Some(session);
                        Ok(info)
                    })();
                    out.result(&id, result);
                }
                "live_mute" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "live voice is not available over ACP");
                        let muted = request["params"]["muted"]
                            .as_bool()
                            .context("live_mute requires params.muted")?;
                        let mut state = live_state(&live);
                        state
                            .session
                            .as_ref()
                            .context("no live voice session is active")?
                            .mute(muted);
                        if muted {
                            stop_speech(&mut state);
                        }
                        Ok(json!({"muted":muted}))
                    })();
                    out.result(&id, result);
                }
                "live_stop" => {
                    let mut state = live_state(&live);
                    stop_speech(&mut state);
                    let stopped = state.session.take().is_some();
                    drop(state);
                    out.result(&id, Ok(json!({"live":false,"stopped":stopped})));
                }
                "live_speak" => {
                    let result = (|| -> Result<Value> {
                        anyhow::ensure!(!acp, "live voice is not available over ACP");
                        let text = request["params"]["text"].as_str().unwrap_or_default();
                        let mut state = live_state(&live);
                        stop_speech(&mut state);
                        if text.trim().is_empty() {
                            return Ok(json!({"speaking":false}));
                        }
                        // Asked for explicitly, so it is read even while replies are muted.
                        let voice = state.session.as_ref().map(|s| s.voice().to_owned());
                        let voice_env = crate::voice::VoiceEnv::from_config(&admin.saved_config()?);
                        let session =
                            crate::voice::live::start(&voice_env, voice.as_deref(), None)?;
                        let cancel = Arc::new(AtomicBool::new(false));
                        state.speech = Some(cancel.clone());
                        drop(state);
                        let text = text.to_owned();
                        let out = out.clone();
                        let speech_request = id.clone();
                        thread::spawn(move || {
                            read_aloud(&session, &text, &cancel, |mut event| {
                                event["speech_request_id"] = speech_request.clone();
                                out.emit(event);
                            });
                        });
                        Ok(json!({"speaking":true}))
                    })();
                    out.result(&id, result);
                }
                "skill_action" if !acp => {
                    let result = admin.saved_config().and_then(|config| {
                        skills::start(
                            &skill_jobs,
                            &out,
                            &admin.layout(),
                            config.skills.registries.clone(),
                            &id,
                            &request["params"],
                        )
                    });
                    if let Err(error) = result {
                        out.result(&id, Err(error));
                    }
                }
                "extension_action" if !acp => {
                    let result = admin.saved_config().and_then(|config| {
                        extensions::start(
                            &extension_jobs,
                            &out,
                            &admin.layout(),
                            config,
                            &id,
                            &request["params"],
                        )
                    });
                    if let Err(error) = result {
                        out.result(&id, Err(error));
                    }
                }
                "mcp_login" if !acp => {
                    let result = auth::ensure_v2(&out)
                        .and_then(|()| admin.saved_config())
                        .and_then(|config| {
                            auth::start_mcp_login(
                                &auth_state,
                                &out,
                                &config,
                                &id,
                                &request["params"],
                            )
                        });
                    if let Err(error) = result {
                        out.result(&id, Err(error));
                    }
                }
                "mcp_logout" if !acp => {
                    let result = auth::ensure_v2(&out).and_then(|()| {
                        auth::mcp_logout(&auth_state, &auth_dir, &request["params"])
                    });
                    out.result(&id, result);
                }
                "benchmark" if !acp => {
                    let params = &request["params"];
                    let action = params
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("open");
                    let valid = params.is_null()
                        || params.as_object().is_some_and(|p| {
                            p.keys().all(|key| key == "action")
                                && p.get("action").is_none_or(Value::is_string)
                        });
                    let result = if !valid || !matches!(action, "open" | "status" | "stop") {
                        Err(coded(
                            ErrorCode::InvalidParams,
                            "benchmark requires action open, status or stop",
                        ))
                    } else if busy.load(Ordering::SeqCst) && action == "open" {
                        Err(coded(
                            ErrorCode::Busy,
                            "wait for the current turn before opening benchmarks",
                        ))
                    } else {
                        crate::benchmark::dashboard::handle(&admin.layout().project_root, action)
                            .map_err(|error| coded(ErrorCode::Failed, error))
                    };
                    out.result(&id, result);
                }
                "changelog" if !acp => out.result(&id, changelog_result(&request["params"])),
                // A check reads installed runtimes and may probe the network for minutes. It runs
                // beside the agent in its own bounded lane, so it takes neither the busy slot nor a
                // read slot. Review and apply still run on the actor, which owns the reviewed
                // plan's ordering.
                "runtime_update" if !acp && request["params"]["action"] == "check" => {
                    let (admin, reply, answer_id, params) = (
                        admin.clone(),
                        out.clone(),
                        id.clone(),
                        request["params"].clone(),
                    );
                    if let Err(error) = read_jobs.spawn_runtime_check(
                        move |cancel| admin.runtime_check(&params, &cancel),
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "verify_model_role" if !acp => {
                    let (admin, reply, answer_id, params) = (
                        admin.clone(),
                        out.clone(),
                        id.clone(),
                        request["params"].clone(),
                    );
                    let (_, current) =
                        Admin::current(&query_cache.lock().unwrap_or_else(|p| p.into_inner()));
                    if let Err(error) = read_jobs.spawn(
                        read_jobs::ReadLane::ModelVerification,
                        move |cancel| admin.verify_model_role(&params, current, cancel),
                        move |result| reply.result(&answer_id, result),
                    ) {
                        out.result(&id, Err(error));
                    }
                }
                "list_jobs"
                | "stop_job"
                | "list_sessions"
                | "resolve_session"
                | "delete_session"
                | "pin_session"
                | "list_models"
                | "set_role_model"
                | "image_settings"
                | "delete_local_model"
                | "settings_schema"
                | "get_settings"
                | "get_default_thinking"
                | "set_default_thinking"
                | "set_setting"
                | "set_settings"
                | "reset_setting"
                | "list_extensions"
                | "get_schema"
                | "list_checks"
                | "add_check"
                | "remove_check"
                | "list_skills"
                | "search_sessions"
                | "session_messages"
                | "code_history"
                | "stats"
                | "project_understanding"
                | "project_experience"
                | "doctor"
                | "list_hooks"
                | "ssh_hosts"
                | "list_worktrees"
                | "list_changes"
                | "commit_preview"
                | "import_candidates"
                | "import_session"
                | "computer_status"
                | "read_image_artifact"
                | "get_available_commands"
                | "training_status"
                    if !acp =>
                {
                    let method = request["method"].as_str().unwrap_or_default().to_owned();
                    if matches!(method.as_str(), "list_jobs" | "stop_job") {
                        out.result(
                            &id,
                            jobs::handle(
                                background.as_ref(),
                                &method,
                                &request["params"],
                                &admin.layout(),
                            ),
                        );
                        continue;
                    }
                    let current =
                        Admin::current(&query_cache.lock().unwrap_or_else(|p| p.into_inner()));
                    if let Some(lane) = Admin::read_lane(&method, &request["params"]) {
                        let (admin, reply, answer_id, params) = (
                            admin.clone(),
                            out.clone(),
                            id.clone(),
                            request["params"].clone(),
                        );
                        if let Err(error) = read_jobs.spawn(
                            lane,
                            move |_| admin.handle(&method, &params, current),
                            move |result| reply.result(&answer_id, result),
                        ) {
                            out.result(&id, Err(error));
                        }
                    } else {
                        out.result(&id, admin.handle(&method, &request["params"], current));
                    }
                }
                _ => {
                    // An unknown method is refused here, before it takes the busy slot: queued
                    // behind the agent it would make `state` report busy and refuse the next
                    // request. ACP methods are translated and checked in `acp.rs` first.
                    if !acp && !known_method(request["method"].as_str().unwrap_or("")) {
                        out.result(&id, Err(unknown_method()));
                        continue;
                    }
                    if acp
                        && request["method"] == "close_session"
                        && request["params"]["_active"] == true
                        && busy.load(Ordering::SeqCst)
                    {
                        if closing.swap(true, Ordering::SeqCst) {
                            out.result(
                                &id,
                                Err(coded(ErrorCode::Busy, "session is already closing")),
                            );
                            continue;
                        }
                        interrupt.store(true, Ordering::SeqCst);
                        maintenance_control.cancel();
                        for (job, running) in task_control.list() {
                            if running {
                                let _ = task_control.cancel(&job);
                            }
                        }
                        if let Ok(mut pending) = pending_approval.lock() {
                            *pending = None;
                        }
                        if let Ok(mut pending) = pending_question.lock() {
                            *pending = None;
                        }
                        cancelling = Some(Instant::now());
                        if commands.send(request).is_err() {
                            break;
                        }
                        continue;
                    }
                    // Serialize idle and mid-turn changes on this reader, so rapid selections
                    // cannot race an earlier set_approval queued on the actor.
                    if !acp && request["method"] == "set_approval" {
                        out.result(
                            &id,
                            live_approval_change(
                                &query_cache,
                                &busy,
                                &prompt_queued,
                                &request["params"],
                            ),
                        );
                        continue;
                    }
                    if busy
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        if !acp && request["method"] == "task_status" {
                            if let Err(error) =
                                live_task_status(&out, &query_cache, &id, &request["params"])
                            {
                                out.result(&id, Err(error));
                            }
                            continue;
                        }
                        // Ensure idle maintenance yields even if an earlier non-turn actor request
                        // took the busy slot while the actor was running `idle_tick`.
                        if matches!(
                            request["method"].as_str(),
                            Some("send" | "retry" | "live_listen")
                        ) {
                            maintenance_control.note_input();
                        } else {
                            maintenance_control.cancel_idle();
                        }
                        out.result(
                            &id,
                            Err(coded(
                                ErrorCode::Busy,
                                "agent busy; use steer, abort or approve",
                            )),
                        );
                        continue;
                    }
                    if matches!(
                        request["method"].as_str(),
                        Some("send" | "retry" | "live_listen")
                    ) {
                        wrap_up.store(false, Ordering::SeqCst);
                        prompt_queued.store(true, Ordering::SeqCst);
                        maintenance_control.note_input();
                    } else if matches!(
                        request["method"].as_str(),
                        Some(
                            "compact"
                                | "memory"
                                | "new_session"
                                | "resume"
                                | "fork_session"
                                | "close_session"
                        )
                    ) {
                        maintenance_control.cancel();
                    } else {
                        maintenance_control.cancel_idle();
                    }
                    interrupt.store(false, Ordering::SeqCst);
                    if out.unavailable() {
                        interrupt.store(true, Ordering::SeqCst);
                        prompt_queued.store(false, Ordering::SeqCst);
                        busy.store(false, Ordering::SeqCst);
                        break;
                    }
                    if !acp
                        && matches!(
                            request["method"].as_str(),
                            Some(
                                "new_session"
                                    | "resume"
                                    | "fork_session"
                                    | "move_session"
                                    | "set_mode"
                                    | "apply_settings"
                            )
                        )
                    {
                        peers.suspend();
                    }
                    if commands.send(request).is_err() {
                        prompt_queued.store(false, Ordering::SeqCst);
                        busy.store(false, Ordering::SeqCst);
                        break;
                    }
                }
            }
        }
        Ok(())
    })();
    input_disconnected.store(true, Ordering::SeqCst);
    // The connection is over: refuse further reads and drop answers still in flight.
    read_jobs.close();
    sides.cancel();
    interrupt.store(true, Ordering::SeqCst);
    if !acp {
        // Invalidate any join still being installed before closing actor input. Never stop a
        // hosted room through the guest operation, and never leave an orphan socket on EOF.
        let _ = crate::collab::room::leave();
        collaboration::hosting::disconnect();
    }
    maintenance_control.cancel();
    for (job, running) in task_control.list() {
        if running {
            let _ = task_control.cancel(&job);
        }
    }
    if let Ok(mut pending) = pending_approval.lock() {
        *pending = None;
    }
    if let Ok(mut pending) = pending_question.lock() {
        *pending = None;
    }
    drop(commands);
    drop(approval_tx);
    drop(question_tx);
    let cleanup = Instant::now();
    while !worker.is_finished() {
        if cleanup.elapsed() >= CLEANUP_TIMEOUT {
            eprintln!(
                "control disconnect cleanup did not settle within 10 seconds; terminating owned actor"
            );
            let _ = crate::flush_stdout_on_exit();
            std::process::exit(1);
        }
        thread::sleep(Duration::from_millis(20));
    }
    let result = worker
        .join()
        .map_err(|_| anyhow::anyhow!("RPC worker panicked"))?;
    stop_speech(&mut live_state(&live));
    input_result?;
    if out.failed.load(Ordering::SeqCst) || out.writer.failed() {
        if let Some(error) = out.writer.failure() {
            return Err(error).context("control stdout failed");
        }
        anyhow::bail!(
            "{}",
            out.failure
                .get()
                .map_or("control transport disconnected", String::as_str)
        );
    }
    result?;
    Ok(())
}

#[cfg(test)]
mod tests;
