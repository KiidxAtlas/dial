//! OpenAI Codex Responses over its WebSocket transport.
//!
//! One socket per session/account/model is reused across turns while it has been idle for at most
//! `MAX_IDLE_REUSE`; a reused socket that fails before any event is replaced and the request
//! replayed in full. A request whose input extends the
//! previous request plus that response's native output items chains with `previous_response_id`
//! and sends only the delta; any mismatch replays the full transcript. Live steering is submitted as
//! `response.steer` and governed by explicit receipts. Steering the server accepted for the final
//! response stays on the socket that accepted it; the next request either reads the server's
//! automatic successor (attach), sends only pending tool output (create), or drops the socket and
//! replays in full (discard).
use super::{Chat, Interrupted, Reply, StreamEvent, ws_setup as setup};
use anyhow::{Context, Result, ensure};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
#[cfg(test)]
use std::net::TcpStream;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::ErrorKind,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};
#[cfg(test)]
use tungstenite::WebSocket;
use tungstenite::{Message, client::IntoClientRequest, stream::MaybeTlsStream};

type Socket = setup::Socket;
/// Steering commands queued for one active response.
const STEER_QUEUE: usize = 8;
/// Longest quiet period a cached socket is trusted for. The backend evicts idle sockets without
/// a close frame; reusing one fails on first use.
const MAX_IDLE_REUSE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerOutcome {
    Accepted { id: String },
    Rejected,
    Uncertain,
}
/// Receipt for one submitted steering message. A dropped sender (socket gone) is `Uncertain`.
pub struct SteerTicket(Receiver<SteerOutcome>);
impl SteerTicket {
    pub fn wait_until(&self, deadline: Instant) -> SteerOutcome {
        self.0
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or(SteerOutcome::Uncertain)
    }
    /// Non-blocking; `None` while the receipt is still outstanding.
    pub fn try_outcome(&self) -> Option<SteerOutcome> {
        match self.0.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(SteerOutcome::Uncertain),
        }
    }
}
struct SteerCommand {
    input: Value,
    outcome: SyncSender<SteerOutcome>,
}
static LIVE: LazyLock<Mutex<HashMap<String, SyncSender<SteerCommand>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Socket plus the append baseline the server holds for it.
struct Session {
    socket: Socket,
    /// Full (unchained) body of the last completed request, without `type`/`previous_response_id`.
    last_request: Option<Value>,
    last_response_id: Option<String>,
    last_response_items: Vec<Value>,
    can_append: bool,
    /// Steering accepted on this socket for `last_response_id`: (steer id, submitted items).
    accepted: Vec<(String, Vec<Value>)>,
    /// When the socket last finished a response (or connected).
    idle_since: Instant,
}
impl Session {
    fn new(socket: Socket) -> Self {
        Self {
            idle_since: Instant::now(),
            socket,
            last_request: None,
            last_response_id: None,
            last_response_items: Vec::new(),
            can_append: false,
            accepted: Vec::new(),
        }
    }
    fn reset_append(&mut self) {
        self.can_append = false;
        self.last_request = None;
        self.last_response_id = None;
        self.last_response_items.clear();
    }
}
static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Socket keys whose server refused the WebSocket upgrade (404, 405, 426), ended a response
/// before completion, or stalled. Like a session's `disableWebsocket`, they use SSE later.
/// Other failures (including interruption, fatal events and steering errors) do not disable WS.
static SSE_ONLY: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Drops the cached sockets for one bound session so the next request starts unchained.
/// Keys are `{session_key}\0{account}\0{model}`; the prefix match is exact on the NUL boundary.
pub fn forget(session_key: &str) {
    let prefix = format!("{session_key}\0");
    let removed: Vec<Session> = {
        let mut sessions = SESSIONS.lock();
        let keys: Vec<String> = sessions
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect();
        keys.iter().filter_map(|key| sessions.remove(key)).collect()
    };
    for mut session in removed {
        let _ = session.socket.close(None);
    }
}

/// Submits exact prepared input for an active response. `None` means local replay is required.
pub fn submit(session_key: &str, input: Value) -> Result<Option<SteerTicket>> {
    ensure!(
        steer_items(&input).is_some(),
        "only plain user messages can steer a Codex response"
    );
    let Some(tx) = LIVE.lock().get(session_key).cloned() else {
        return Ok(None);
    };
    let (outcome, receiver) = std::sync::mpsc::sync_channel(1);
    match tx.try_send(SteerCommand { input, outcome }) {
        Ok(()) => Ok(Some(SteerTicket(receiver))),
        // Full queue or finished response: the caller replays locally; nothing was submitted.
        Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => Ok(None),
    }
}

/// Only user message items may steer.
fn steer_items(input: &Value) -> Option<&Vec<Value>> {
    let items = input.as_array().filter(|items| !items.is_empty())?;
    items
        .iter()
        .all(|item| item["role"] == "user" && (item["type"].is_null() || item["type"] == "message"))
        .then_some(items)
}

/// Deep equality ignoring `exclude` keys at the top level of objects.
fn equal_without(a: &Value, b: &Value, exclude: &[&str]) -> bool {
    match (a.as_object(), b.as_object()) {
        (Some(a), Some(b)) => {
            let keys = |m: &Map<String, Value>| {
                m.keys()
                    .filter(|k| !exclude.contains(&k.as_str()))
                    .cloned()
                    .collect::<HashSet<_>>()
            };
            keys(a) == keys(b) && keys(a).iter().all(|k| a[k] == b[k])
        }
        _ => a == b,
    }
}

/// Items appended beyond previous input + response output, or
/// `None` when options differ or history mutated.
fn delta_input(previous: &Value, response_items: &[Value], current: &Value) -> Option<Vec<Value>> {
    const TOP: &[&str] = &[
        "input",
        "client_metadata",
        "service_tier",
        "previous_response_id",
        "type",
    ];
    let (prior, input) = (previous["input"].as_array()?, current["input"].as_array()?);
    if !equal_without(previous, current, TOP) {
        return None;
    }
    let baseline = prior.len() + response_items.len();
    if input.len() <= baseline {
        return None;
    }
    for (item, candidate) in prior.iter().chain(response_items).zip(input) {
        let omit: &[&str] = if matches!(
            item["type"].as_str(),
            Some("message" | "function_call" | "custom_tool_call")
        ) {
            &["status", "id"]
        } else {
            &["status"]
        };
        if !equal_without(item, candidate, omit) {
            return None;
        }
    }
    Some(input[baseline..].to_vec())
}

enum Plan {
    Attach,
    Create(Vec<Value>),
    Discard,
}
/// Identity of a steering item across submission and replay.
fn steer_key(item: &Value) -> String {
    if item["role"] != "user" {
        return format!(
            "\0{}:{}",
            item["type"].as_str().unwrap_or(""),
            item["call_id"]
                .as_str()
                .or(item["id"].as_str())
                .unwrap_or("")
        );
    }
    let content = match &item["content"] {
        Value::String(text) => json!([{"type":"input_text","text":text}]),
        Value::Array(parts) => Value::Array(
            parts
                .iter()
                .map(|part| {
                    let mut part = part.clone();
                    if let Some(map) = part.as_object_mut() {
                        map.remove("detail");
                    }
                    part
                })
                .collect(),
        ),
        other => other.clone(),
    };
    content.to_string()
}
/// Chooses how a steered request is sent.
fn plan_steered(delta: Option<&[Value]>, steering: &[Value]) -> Plan {
    let Some(delta) = delta else {
        return Plan::Discard;
    };
    let mut next = 0;
    let mut rest = Vec::new();
    for item in delta {
        if next < steering.len() && steer_key(item) == steer_key(&steering[next]) {
            next += 1;
        } else {
            rest.push(item.clone());
        }
    }
    if next < steering.len() {
        return Plan::Discard;
    }
    if rest.is_empty() {
        return Plan::Attach;
    }
    if rest.iter().any(|item| {
        item["type"]
            .as_str()
            .is_some_and(|t| t.ends_with("_output"))
    }) {
        Plan::Create(rest)
    } else {
        Plan::Discard
    }
}

/// `None` selects HTTP streaming before any response callbacks have run. An incomplete WS
/// response remains an error so the caller can discard partial callbacks before retrying via SSE.
#[allow(clippy::too_many_arguments)]
pub(in crate::llm) fn exchange(
    endpoint: super::responses::Endpoint<'_>,
    chat: &Chat,
    timeout: u64,
    on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
    interrupt: Arc<AtomicBool>,
    profile: Option<&super::profiles::ModelProfile>,
    cache_key: Option<&str>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
    session_key: &str,
) -> Result<Option<Reply>> {
    let (replay_scope, chat) = super::responses::validate_history(endpoint, chat)?;
    let chat = &*chat;
    let mut body = super::responses::request_codex(endpoint.model, chat, profile)?;
    if super::responses::sends_prompt_cache_key(profile, true, endpoint.url)
        && let Some(key) = cache_key
    {
        body["prompt_cache_key"] = json!(key);
    }
    super::responses::apply_dialect(
        &mut body,
        super::responses::dialect(endpoint.url, true, endpoint.model),
    );
    // A WebSocket frame carries no per-request headers: this turn's state rides in
    // `client_metadata`, which the append comparison ignores.
    super::responses::begin_codex_turn(session_key, chat);
    if let Some(state) = super::responses::codex_turn_state(session_key) {
        body["client_metadata"][super::responses::TURN_STATE_HEADER] = json!(state);
    }
    let identity = identity(endpoint, session_key, body["service_tier"].as_str());
    let socket_key = format!(
        "{session_key}\0{}\0{}",
        endpoint.account_id.unwrap_or(""),
        endpoint.model
    );
    // Take the entry in its own statement: a `match` on `lock().remove(..)` would keep the global
    // session mutex held while an expired socket's close frame is written.
    let taken = SESSIONS.lock().remove(&socket_key);
    let cached = match taken {
        Some(mut idle) if idle.idle_since.elapsed() > MAX_IDLE_REUSE => {
            // Replay in full on a fresh socket; any accepted steering is carried as history.
            let _ = idle.socket.close(None);
            None
        }
        cached => cached,
    };
    let reused = cached.is_some();
    let mut route = if reused {
        "websocket_reused"
    } else {
        "websocket_new"
    };
    let mut session = match cached {
        Some(session) => session,
        None if SSE_ONLY.lock().contains(&socket_key) => {
            super::wire::set_route("http_fallback_pinned");
            return Ok(None);
        }
        // A failed handshake can select SSE immediately: no response data has been delivered.
        None => match connect(endpoint, &identity, timeout, &interrupt) {
            Ok(socket) => Session::new(socket),
            Err(error) => {
                if error.downcast_ref::<Interrupted>().is_some() {
                    return Err(error);
                }
                if let Some(tungstenite::Error::Http(response)) =
                    error.downcast_ref::<tungstenite::Error>()
                    && matches!(response.status().as_u16(), 200 | 404 | 405 | 426)
                {
                    SSE_ONLY.lock().insert(socket_key);
                }
                super::wire::set_route("http_fallback_setup");
                return Ok(None);
            }
        },
    };
    // Chain over the reused socket when the transcript strictly extends the append baseline.
    let chained_delta = if session.can_append
        && session.last_request.as_ref().is_some_and(|last| {
            (last["service_tier"] == "ultrafast") == (body["service_tier"] == "ultrafast")
        }) {
        let delta = session
            .last_request
            .as_ref()
            .and_then(|last| delta_input(last, &session.last_response_items, &body))
            .filter(|d| !d.is_empty());
        if delta.is_none() {
            session.reset_append();
        }
        delta
    } else {
        None
    };
    let accepted = std::mem::take(&mut session.accepted);
    let mut outgoing = None::<Value>;
    let mut attach = HashSet::<String>::new();
    if !accepted.is_empty() {
        let steering: Vec<Value> = accepted
            .iter()
            .flat_map(|(_, items)| items.iter().cloned())
            .collect();
        match plan_steered(chained_delta.as_deref(), &steering) {
            Plan::Attach => attach = accepted.into_iter().map(|(id, _)| id).collect(),
            Plan::Create(input) => {
                outgoing = Some(chained(&body, session.last_response_id.as_deref(), input))
            }
            Plan::Discard => {
                // The server continues from input this request cannot line up with: a fresh
                // socket drops that queue and the full transcript carries the steering.
                let _ = session.socket.close(None);
                session = match connect(endpoint, &identity, timeout, &interrupt) {
                    Ok(socket) => Session::new(socket),
                    Err(error) if error.downcast_ref::<Interrupted>().is_some() => {
                        return Err(error);
                    }
                    Err(_) => {
                        super::wire::set_route("http_fallback_reconnect");
                        return Ok(None);
                    }
                };
                route = "websocket_new";
                outgoing = Some(body.clone());
            }
        }
    } else {
        outgoing = Some(match (chained_delta, session.last_response_id.as_deref()) {
            (Some(delta), Some(id)) => chained(&body, Some(id), delta),
            _ => body.clone(),
        });
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(STEER_QUEUE);
    LIVE.lock().insert(session_key.to_owned(), tx);
    let mut run = Run {
        pending: VecDeque::new(),
        accepted: Vec::new(),
        tainted: false,
        response_id: None,
        turn_state: None,
    };
    super::wire::set_route(route);
    let mut result = stream(
        &mut session.socket,
        outgoing.as_ref(),
        &body,
        &attach,
        &rx,
        &mut run,
        timeout,
        &interrupt,
        on_text,
        on_event,
    );
    let replay = match &result {
        // Accepted steering never reached a successor: send this request explicitly, steering
        // included as ordinary history, on a fresh socket.
        Err(error) if error.downcast_ref::<SteerCommitFailed>().is_some() => true,
        // A reused socket the server already dropped fails before any event: nothing reached
        // the caller, so replay in full on a fresh socket rather than pin this key to SSE.
        Err(error) => reused && error.downcast_ref::<SocketGone>().is_some(),
        Ok(_) => false,
    };
    if replay {
        let _ = session.socket.close(None);
        for (_, _, ticket) in run.pending.drain(..) {
            let _ = ticket.send(SteerOutcome::Uncertain);
        }
        session = match connect(endpoint, &identity, timeout, &interrupt) {
            Ok(socket) => Session::new(socket),
            Err(error) => {
                LIVE.lock().remove(session_key);
                while let Ok(command) = rx.try_recv() {
                    let _ = command.outcome.send(SteerOutcome::Rejected);
                }
                return if error.downcast_ref::<Interrupted>().is_some() {
                    Err(error)
                } else {
                    super::wire::set_route("http_fallback_reconnect");
                    Ok(None)
                };
            }
        };
        run = Run {
            pending: VecDeque::new(),
            accepted: Vec::new(),
            tainted: false,
            response_id: None,
            turn_state: None,
        };
        super::wire::set_route("websocket_new_replay");
        result = stream(
            &mut session.socket,
            Some(&body),
            &body,
            &HashSet::new(),
            &rx,
            &mut run,
            timeout,
            &interrupt,
            on_text,
            on_event,
        );
    }
    let mut result = result.map_err(|error| match error.downcast::<SocketGone>() {
        Ok(gone) => super::stream::IncompleteStream(gone.0).into(),
        Err(error) => error,
    });
    LIVE.lock().remove(session_key);
    // Commands queued after the response ended were never submitted.
    while let Ok(command) = rx.try_recv() {
        let _ = command.outcome.send(SteerOutcome::Rejected);
    }
    // Receipts still outstanding are unknowable once this response is over.
    let uncertain = !run.pending.is_empty();
    for (_, _, ticket) in run.pending.drain(..) {
        let _ = ticket.send(SteerOutcome::Uncertain);
    }
    let tainted = run.tainted || uncertain;
    if let Ok(reply) = &mut result {
        super::responses::stamp_history(reply, &replay_scope);
    }
    match &result {
        Ok(reply) => {
            // Only a completed attempt's turn state is kept; a failed one never leaks into the turn.
            if let Some(state) = run.turn_state.as_deref() {
                super::responses::record_codex_turn_state(session_key, state);
            }
            let items: Vec<Value> = reply
                .provider_content
                .iter()
                .filter(|item| item["type"] == "dial_response_item")
                .map(|item| item["item"].clone())
                .collect();
            match run
                .response_id
                .clone()
                .filter(|_| items.len() == reply.provider_content.len())
            {
                Some(id) => {
                    session.last_request = Some(body);
                    session.last_response_id = Some(id);
                    session.last_response_items = items;
                    session.can_append = true;
                }
                None => session.reset_append(),
            }
            if !run.accepted.is_empty() || tainted {
                if !tainted && session.can_append {
                    session.accepted = std::mem::take(&mut run.accepted);
                } else {
                    // No stray successor may stream into a later request.
                    let _ = session.socket.close(None);
                    return result.map(Some);
                }
            }
            session.idle_since = Instant::now();
            SESSIONS.lock().insert(socket_key, session);
        }
        Err(error) => {
            if error
                .downcast_ref::<super::stream::IncompleteStream>()
                .is_some()
                || error
                    .downcast_ref::<super::stream::StalledStream>()
                    .is_some()
            {
                // Never retry inline after callbacks: partial text/tool data belongs to the
                // failed attempt. Only a subsequent exchange may select HTTP streaming.
                SSE_ONLY.lock().insert(socket_key);
            }
            let _ = session.socket.close(None);
        }
    }
    result.map(Some)
}

fn chained(body: &Value, previous: Option<&str>, input: Vec<Value>) -> Value {
    // Copy options, not the transcript that this delta replaces. `exchange` takes only
    // Responses request objects and keeps the full body for validation and replay.
    let mut request = Value::Object(
        body.as_object()
            .expect("Responses request object")
            .iter()
            .filter(|(key, _)| key.as_str() != "input")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    if let Some(id) = previous {
        request["previous_response_id"] = json!(id);
    }
    request["input"] = Value::Array(input);
    request
}

fn transport(socket: &mut Socket) -> &mut setup::Transport {
    match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream,
        MaybeTlsStream::Rustls(stream) => &mut stream.sock,
        _ => unreachable!("connect rejects unsupported TLS transports"),
    }
}

/// Per-response steering bookkeeping.
struct Run {
    /// Submitted, unacknowledged: (previous_response_id, items, receipt).
    pending: VecDeque<(String, Vec<Value>, SyncSender<SteerOutcome>)>,
    accepted: Vec<(String, Vec<Value>)>,
    tainted: bool,
    response_id: Option<String>,
    /// `x-codex-turn-state` mirrored into this response's `response.metadata` event.
    turn_state: Option<String>,
}

#[derive(Debug)]
struct SteerCommitFailed;
impl std::fmt::Display for SteerCommitFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("accepted steering was not committed to a successor response")
    }
}
impl std::error::Error for SteerCommitFailed {}

/// The socket failed before the server sent any event for this request; leaves `exchange` as
/// `IncompleteStream`.
#[derive(Debug)]
struct SocketGone(&'static str);
impl std::fmt::Display for SocketGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for SocketGone {}

/// Writes can discover dead cached sockets just as reads can. Mid-response writes recover via an
/// incomplete stream so retries use SSE; never replay inline after callbacks. The request write
/// itself reports `SocketGone`, which `exchange` may replay on a fresh socket.
fn write_error(error: tungstenite::Error) -> anyhow::Error {
    match error {
        tungstenite::Error::Io(_)
        | tungstenite::Error::ConnectionClosed
        | tungstenite::Error::AlreadyClosed
        | tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        ) => super::stream::IncompleteStream(
            "Codex WebSocket write failed before response.completed; no tool calls were executed",
        )
        .into(),
        error => error.into(),
    }
}

#[allow(clippy::too_many_arguments)]
fn stream(
    socket: &mut Socket,
    outgoing: Option<&Value>,
    full: &Value,
    attach: &HashSet<String>,
    rx: &Receiver<SteerCommand>,
    run: &mut Run,
    timeout: u64,
    interrupt: &Arc<AtomicBool>,
    on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    let reasoning_requested = super::responses::requests_reasoning(full)
        || outgoing.is_some_and(super::responses::requests_reasoning);
    let patience =
        super::Patience::for_stream(timeout, false).expecting_reasoning(reasoning_requested);
    transport(socket).bind(Arc::clone(interrupt), patience.clone());
    let result = stream_bound(
        socket,
        outgoing,
        full,
        attach,
        rx,
        run,
        &patience,
        reasoning_requested,
        interrupt,
        on_text,
        on_event,
    );
    transport(socket).detach();
    // TLS/tungstenite wrap transport errors; restore the request's typed outcome before
    // socket-error classification can trigger replay or pin this session to SSE.
    if result.is_err() {
        if interrupt.load(Ordering::Relaxed) {
            return Err(Interrupted.into());
        }
        if patience.remaining().is_some_and(|left| left.is_zero()) {
            return Err(super::stream::StalledStream.into());
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn stream_bound(
    socket: &mut Socket,
    outgoing: Option<&Value>,
    full: &Value,
    attach: &HashSet<String>,
    rx: &Receiver<SteerCommand>,
    run: &mut Run,
    patience: &super::Patience,
    reasoning_requested: bool,
    interrupt: &AtomicBool,
    on_text: &mut Option<&mut dyn FnMut(&str) -> bool>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    if let Some(body) = outgoing {
        let mut request = body
            .as_object()
            .cloned()
            .context("invalid Codex request body")?;
        request.insert("type".into(), json!("response.create"));
        let wire = Value::Object(request).to_string();
        let prompt = body.get("previous_response_id").is_some().then_some(full);
        super::wire::record_with_prompt(wire.as_bytes(), prompt, "websocket");
        super::usage::transport_attempt()?;
        socket.send(Message::Text(wire.into())).map_err(|error| {
            match write_error(error).downcast::<super::stream::IncompleteStream>() {
                Ok(gone) => SocketGone(gone.0).into(),
                Err(error) => error,
            }
        })?;
    }
    let mut received = false;
    let mut acc = super::responses::Accumulator::default();
    let mut bytes = 0usize;
    let mut content_seen = false;
    loop {
        if interrupt.load(Ordering::Relaxed) {
            return Err(Interrupted.into());
        }
        if patience.remaining().is_some_and(|left| left.is_zero()) {
            return Err(super::stream::StalledStream.into());
        }
        while let Ok(command) = rx.try_recv() {
            let (Some(id), Some(items)) = (
                run.response_id.clone(),
                steer_items(&command.input).cloned(),
            ) else {
                let _ = command.outcome.send(SteerOutcome::Rejected);
                continue;
            };
            let frame =
                json!({"type":"response.steer","previous_response_id":id,"input":command.input});
            if let Err(error) = socket.send(Message::Text(frame.to_string().into())) {
                let _ = command.outcome.send(SteerOutcome::Uncertain);
                run.tainted = true;
                return Err(
                    write_error(error).context("Codex WebSocket steering submission failed")
                );
            }
            run.pending.push_back((id, items, command.outcome));
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                received = true;
                bytes = bytes.saturating_add(text.len());
                ensure!(
                    bytes <= super::MAX_STREAM_BYTES,
                    "Codex WebSocket response exceeded size limit"
                );
                let event: Value =
                    serde_json::from_str(text.as_ref()).context("invalid Codex WebSocket event")?;
                let kind = event["type"].as_str().unwrap_or("");
                if kind == "response.steer.accepted" || kind == "response.steer.failed" {
                    let steer = &event["steer"];
                    let previous = steer["previous_response_id"].as_str().unwrap_or("");
                    let id = steer["id"].as_str().unwrap_or("");
                    if kind == "response.steer.failed"
                        && !id.is_empty()
                        && run.accepted.iter().any(|(accepted, _)| accepted == id)
                    {
                        // Accepted input the server later failed to commit to a successor.
                        run.accepted.retain(|(accepted, _)| accepted != id);
                        run.tainted = true;
                    }
                    if kind == "response.steer.failed" && attach.contains(id) && !content_seen {
                        return Err(SteerCommitFailed.into());
                    }
                    if let Some(index) = run
                        .pending
                        .iter()
                        .position(|(response, _, _)| response == previous)
                    {
                        let (_, items, ticket) = run.pending.remove(index).expect("index exists");
                        if kind == "response.steer.accepted" && !id.is_empty() {
                            run.accepted.push((id.to_owned(), items));
                            let _ = ticket.send(SteerOutcome::Accepted { id: id.to_owned() });
                        } else {
                            let _ = ticket.send(SteerOutcome::Rejected);
                        }
                    }
                    continue;
                }
                if kind == "response.metadata" {
                    // The WebSocket has no per-response HTTP headers; the backend mirrors them here.
                    if run.turn_state.is_none() {
                        run.turn_state = event["headers"][super::responses::TURN_STATE_HEADER]
                            .as_str()
                            .map(str::to_owned);
                    }
                    continue;
                }
                if kind == "response.created" {
                    run.response_id = event
                        .pointer("/response/id")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                }
                if outgoing.is_none() && !content_seen {
                    // A previously accepted steer created this successor server-side. Count
                    // it when attached output first arrives, not for steer acknowledgments.
                    super::usage::transport_attempt()?;
                }
                content_seen = true;
                if super::responses::advances_reply_event(&event) {
                    patience.mark_event();
                }
                super::responses::track_reasoning(&event, reasoning_requested, patience);
                if acc.feed_event(
                    &event,
                    &mut |s| on_text.as_deref_mut().is_none_or(|cb| cb(s)),
                    on_event,
                )? {
                    return acc.finish();
                }
            }
            Ok(Message::Ping(payload)) => {
                socket.send(Message::Pong(payload)).map_err(write_error)?
            }
            Ok(Message::Close(_)) => {
                const CLOSED: &str =
                    "Codex WebSocket closed before response.completed; no tool calls were executed";
                return Err(if received {
                    super::stream::IncompleteStream(CLOSED).into()
                } else {
                    SocketGone(CLOSED).into()
                });
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                if patience
                    .remaining()
                    .is_some_and(|remaining| remaining.is_zero())
                {
                    return Err(super::stream::StalledStream.into());
                }
            }
            Err(
                tungstenite::Error::Io(_)
                | tungstenite::Error::ConnectionClosed
                | tungstenite::Error::AlreadyClosed
                | tungstenite::Error::Protocol(
                    tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
                ),
            ) => {
                const DROPPED: &str = "Codex WebSocket dropped before response.completed; no tool calls were executed";
                return Err(if received {
                    super::stream::IncompleteStream(DROPPED).into()
                } else {
                    SocketGone(DROPPED).into()
                });
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Handshake identity for one session's socket (`responses::codex_headers`).
fn identity(
    endpoint: super::responses::Endpoint<'_>,
    session_key: &str,
    service_tier: Option<&str>,
) -> Vec<(&'static str, String)> {
    super::responses::codex_headers(&super::responses::CodexIdentity {
        account_id: endpoint.account_id.unwrap_or(""),
        token: endpoint.token,
        model: endpoint.model,
        service_tier,
        session: Some(session_key),
        websocket: true,
    })
}

fn connect(
    endpoint: super::responses::Endpoint<'_>,
    identity: &[(&'static str, String)],
    timeout: u64,
    interrupt: &Arc<AtomicBool>,
) -> Result<Socket> {
    let mut url = url::Url::parse(endpoint.url)?;
    url.set_scheme(if url.scheme() == "https" { "wss" } else { "ws" })
        .map_err(|_| anyhow::anyhow!("invalid Codex WebSocket scheme"))?;
    let mut request = url.as_str().into_client_request()?;
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", endpoint.token).parse()?,
    );
    // The same identity as the SSE path (`responses::codex_headers`); an absent account is omitted.
    for (name, value) in identity {
        if *name == "chatgpt-account-id" && value.is_empty() {
            continue;
        }
        request.headers_mut().insert(
            tungstenite::http::HeaderName::from_bytes(name.as_bytes())?,
            value.parse()?,
        );
    }
    setup::upgrade(
        &url,
        request,
        timeout,
        interrupt,
        None,
        (timeout > 0).then(|| Duration::from_secs(timeout)),
    )
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod loopback;
