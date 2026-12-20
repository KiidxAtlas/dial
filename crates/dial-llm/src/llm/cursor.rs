//! Cursor native transport: Connect framing with hand-encoded protobuf for Cursor's agent protocol.
//!
//! The server streams `AgentServerMessage` frames over `RunSSE`. Dial sends the run request and
//! every client reply as unary `BidiAppend` calls from a dedicated uplink thread, which also sends
//! heartbeats while the stream is open. MCP tool calls are handed to Dial's own tool loop: the
//! model's call becomes a `ToolCall`, and the server receives a handoff result so the turn can end.
//! Cursor-side shell, file, and search tools and hosted approvals are not served.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::Patience;
use super::connect::{Enc, FLAG_COMPRESSED, FLAG_END_STREAM, Fields, Frames, frame, gunzip};
use super::errors::{Classified, ErrorClass};
use super::oauth::util::uuid_v4;
use super::profiles::ModelProfile;
use super::transports::{OnText, Route};
use super::{Chat, Interrupted, Reply, StreamEvent, ToolCall};

const RUN_SSE_PATH: &str = "/agent.v1.AgentService/RunSSE";
const BIDI_APPEND_PATH: &str = "/aiserver.v1.BidiService/BidiAppend";
const CLIENT_VERSION: &str = "cli-2026.09.02-c22c1a3";
const PROVIDER_IDENTIFIER: &str = "dial";
const APPEND_BASE_TIMEOUT_SECS: u64 = 60;
const APPEND_BYTES_PER_SECOND: usize = 128 * 1024;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const UPLINK_POLL: Duration = Duration::from_millis(200);
const HANDOFF_TEXT: &str = "Dial received this tool call and will run it on the client. Do not call this tool again in this turn. End the turn now and wait for the tool result.";
const UNSERVED_EXEC: &str =
    "Dial does not serve this Cursor-side tool; use Dial's own tools instead.";
const UNAPPROVED_REQUEST: &str =
    "Dial does not approve Cursor-hosted requests; continue without it.";
const RESERVED_HEADERS: [&str; 10] = [
    "authorization",
    "content-type",
    "connect-protocol-version",
    "x-request-id",
    "x-cursor-client-version",
    "x-cursor-client-type",
    "x-ghost-mode",
    "x-cursor-streaming",
    "host",
    "content-length",
];

/// `AgentClientMessage` field numbers.
const CLIENT_RUN_REQUEST: u32 = 1;
const CLIENT_EXEC: u32 = 2;
const CLIENT_KV: u32 = 3;
const CLIENT_CONTROL: u32 = 5;
const CLIENT_HEARTBEAT: u32 = 7;
const CLIENT_INTERACTION_RESPONSE: u32 = 6;

/// `AgentServerMessage` field numbers.
const SERVER_INTERACTION_UPDATE: u32 = 1;
const SERVER_EXEC: u32 = 2;
const SERVER_KV: u32 = 4;
const SERVER_INTERACTION_QUERY: u32 = 7;

/// `InteractionQuery` oneof field numbers that Dial answers with a rejection.
const QUERY_APPROVAL_FIELDS: [u32; 5] = [2, 4, 5, 6, 9];
const QUERY_ASK_QUESTION: u32 = 3;
const QUERY_CREATE_PLAN: u32 = 7;
const QUERY_SETUP_VM: u32 = 8;

/// Sends one `AgentClientMessage` (raw protobuf bytes) through the uplink.
type SendFn<'a> = dyn Fn(Vec<u8>) -> Result<()> + 'a;

/// Base conversation id → rotated wire id. Cursor can pin a bare `resource_exhausted` rejection
/// to one conversation id; the rotation moves later turns of that conversation to a fresh id.
static ROTATED_CONVERSATIONS: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Rotated ids that have not completed a turn yet; such an id is never rotated again, so real
/// account exhaustion still surfaces.
static FRESH_ROTATIONS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
const ROTATION_LIMIT: usize = 256;
/// Access tokens exchanged from a `CURSOR_API_KEY`, keyed by a hash of key and endpoint.
static EXCHANGED_KEYS: LazyLock<Mutex<HashMap<String, (String, Instant)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
const API_KEY_EXCHANGE_PATH: &str = "/auth/exchange_user_api_key";
const EXCHANGED_TOKEN_SKEW: Duration = Duration::from_secs(5 * 60);
const EXCHANGED_TOKEN_DEFAULT_TTL: Duration = Duration::from_secs(55 * 60);
const IMAGE_PLACEHOLDER: &str =
    "[image omitted: Cursor receives images only with the current user message]";

pub(super) fn exchange(
    route: &Route<'_>,
    req: &Chat,
    timeout: u64,
    on_text: OnText<'_, '_>,
    interrupt: Arc<AtomicBool>,
    _profile: Option<&ModelProfile>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    let credential = route
        .auth
        .filter(|token| !token.is_empty())
        .context("Cursor requires sign-in; run /providers and sign in to Cursor")?;
    let token = access_token(route, credential, timeout, &interrupt)?;
    let base_id = route
        .session_id
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let conversation_id = base_id
        .as_deref()
        .and_then(|id| locked(&ROTATED_CONVERSATIONS).get(id).cloned())
        .or_else(|| base_id.clone())
        .unwrap_or_else(uuid_v4);
    let mut emitted = false;
    let first = attempt(
        route,
        req,
        Turn {
            timeout,
            token: &token,
            conversation_id: &conversation_id,
            emitted: &mut emitted,
        },
        &mut *on_text,
        Arc::clone(&interrupt),
        &mut *on_event,
    );
    let (result, used) = match first {
        // Nothing reached the caller, so one fresh conversation can still carry this turn.
        Err(error)
            if !emitted
                && is_resource_exhausted(&error)
                && !locked(&FRESH_ROTATIONS).contains(&conversation_id) =>
        {
            let rotated = uuid_v4();
            if let Some(base) = &base_id {
                let mut map = locked(&ROTATED_CONVERSATIONS);
                if map.len() >= ROTATION_LIMIT {
                    map.clear();
                }
                map.insert(base.clone(), rotated.clone());
                let mut fresh = locked(&FRESH_ROTATIONS);
                if fresh.len() >= ROTATION_LIMIT {
                    fresh.clear();
                }
                fresh.insert(rotated.clone());
            }
            let mut emitted = false;
            let retried = attempt(
                route,
                req,
                Turn {
                    timeout,
                    token: &token,
                    conversation_id: &rotated,
                    emitted: &mut emitted,
                },
                on_text,
                interrupt,
                on_event,
            );
            (retried, rotated)
        }
        other => (other, conversation_id),
    };
    if result.is_ok() {
        locked(&FRESH_ROTATIONS).remove(&used);
    }
    result
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A Connect `resource_exhausted`, whether from the end-of-stream trailer or an error body.
fn is_resource_exhausted(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Classified>()
        .is_some_and(|classified| {
            classified
                .to_string()
                .starts_with("Cursor resource_exhausted")
        })
}

/// Signed-in and `CURSOR_ACCESS_TOKEN` credentials are access-token JWTs; anything else is a
/// `CURSOR_API_KEY`, exchanged once for an access token and reused until shortly before expiry.
fn access_token(
    route: &Route<'_>,
    credential: &str,
    timeout: u64,
    interrupt: &Arc<AtomicBool>,
) -> Result<String> {
    if super::oauth::util::jwt_claims(credential).is_some() {
        return Ok(credential.to_owned());
    }
    let base = route.base_url.trim_end_matches('/');
    let key = {
        let mut digest = Sha256::new();
        digest.update(credential.as_bytes());
        digest.update([0]);
        digest.update(base.as_bytes());
        digest
            .finalize()
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    if let Some((token, expires)) = locked(&EXCHANGED_KEYS).get(&key)
        && *expires > Instant::now()
    {
        return Ok(token.clone());
    }
    let url = format!("{base}{API_KEY_EXCHANGE_PATH}");
    let mut response = super::send_with_headers(
        &url,
        Some(credential),
        &json!({}),
        timeout,
        None,
        Some(Arc::clone(interrupt)),
        &[],
    )
    .context("exchanging CURSOR_API_KEY for an access token")?;
    super::check_http_status(&mut response, Some(credential), None)
        .context("Cursor refused the CURSOR_API_KEY exchange")?;
    let bytes = super::read_bounded(response.body_mut().as_reader(), super::ERROR_EXCERPT_BYTES)
        .context("reading the Cursor API key exchange")?;
    ensure!(
        !bytes.truncated,
        "Cursor API key exchange response exceeded the limit"
    );
    let value: Value = serde_json::from_slice(&bytes.data)
        .context("Cursor API key exchange returned invalid JSON")?;
    let token = value["accessToken"]
        .as_str()
        .filter(|token| !token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic()))
        .context("Cursor API key exchange returned no access token")?
        .to_owned();
    let lifetime = super::oauth::util::jwt_claims(&token)
        .and_then(|claims| claims["exp"].as_u64())
        .and_then(|exp| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs();
            Duration::from_secs(exp.checked_sub(now)?).checked_sub(EXCHANGED_TOKEN_SKEW)
        })
        .unwrap_or(EXCHANGED_TOKEN_DEFAULT_TTL);
    let mut cache = locked(&EXCHANGED_KEYS);
    if cache.len() >= ROTATION_LIMIT {
        cache.clear();
    }
    cache.insert(key, (token.clone(), Instant::now() + lifetime));
    Ok(token)
}

/// One run on one conversation id; `emitted` records whether anything reached the caller.
struct Turn<'a> {
    timeout: u64,
    token: &'a str,
    conversation_id: &'a str,
    emitted: &'a mut bool,
}

fn attempt(
    route: &Route<'_>,
    req: &Chat,
    Turn {
        timeout,
        token,
        conversation_id,
        emitted,
    }: Turn<'_>,
    on_text: OnText<'_, '_>,
    interrupt: Arc<AtomicBool>,
    on_event: &mut dyn FnMut(&StreamEvent) -> bool,
) -> Result<Reply> {
    let request_id = uuid_v4();
    let run = run_request(req, route.model, conversation_id)?;
    let tools = tool_definitions(&req.tools)?;
    let base = route.base_url.trim_end_matches('/');

    let mut headers = vec![
        ("authorization".to_owned(), format!("Bearer {token}")),
        ("x-cursor-client-type".to_owned(), "cli".to_owned()),
        (
            "x-cursor-client-version".to_owned(),
            CLIENT_VERSION.to_owned(),
        ),
        ("x-ghost-mode".to_owned(), "true".to_owned()),
        ("connect-protocol-version".to_owned(), "1".to_owned()),
        ("x-request-id".to_owned(), request_id.clone()),
        ("x-cursor-streaming".to_owned(), "true".to_owned()),
    ];
    headers.extend(
        route
            .headers
            .iter()
            .filter(|(name, _)| {
                !RESERVED_HEADERS
                    .iter()
                    .any(|r| name.eq_ignore_ascii_case(r))
            })
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
    );

    let append_url = format!("{base}{BIDI_APPEND_PATH}");
    let uplink = Uplink::start(UplinkCtx {
        agent: super::agent_for(
            &append_url,
            APPEND_BASE_TIMEOUT_SECS,
            Some(Arc::clone(&interrupt)),
            None,
        ),
        url: append_url,
        token: token.to_owned(),
        headers: headers.clone(),
        request_id: request_id.clone(),
        interrupt: Arc::clone(&interrupt),
        stop: Arc::new(AtomicBool::new(false)),
        failure: Arc::new(Mutex::new(None)),
    })?;
    uplink.send(run)?;

    let mut id = Enc(Vec::new());
    id.string(1, &request_id);
    let body = frame(0, &id.0)?;
    let url = format!("{base}{RUN_SSE_PATH}");
    headers.push((
        "content-type".to_owned(),
        "application/connect+proto".to_owned(),
    ));
    let refs = as_refs(&headers);
    let local = super::host_of(route.base_url).is_some_and(|host| super::is_local_host(&host));
    let patience = Patience::for_stream(timeout, local);
    let stream_patience = patience.clone();
    let mut response = super::send_prepared_with_headers(
        &url,
        None,
        &body,
        timeout,
        Some(patience),
        Some(Arc::clone(&interrupt)),
        &refs,
    )?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let hints = super::retry::server_delay(response.headers());
        let bounded =
            super::read_bounded(response.body_mut().as_reader(), super::ERROR_EXCERPT_BYTES)
                .context("reading Cursor error response")?;
        return Err(http_failure(status, &bounded, Some(token), hints));
    }

    let send = |bytes: Vec<u8>| uplink.send(bytes);
    let mut session = Session::new(&send, tools);
    let mut reader = response.body_mut().as_reader();
    let mut frames = Frames::default();
    let mut chunk = vec![0u8; 16 * 1024];
    let mut total = 0usize;
    let mut decoded_bytes = 0usize;
    'read: loop {
        if interrupt.load(Ordering::SeqCst) {
            return Err(Interrupted.into());
        }
        if let Some(error) = uplink.take_failure() {
            return Err(error);
        }
        let read = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(super::stream::frame_read_error(
                    error,
                    &stream_patience,
                    Some(token),
                ));
            }
        };
        total += read;
        ensure!(
            total <= super::MAX_STREAM_BYTES,
            "Cursor stream exceeded the {} MiB response limit",
            super::MAX_STREAM_BYTES / (1024 * 1024)
        );
        for (flags, payload) in frames.push(&chunk[..read])? {
            // Silence is judged per decoded frame, as it is for SSE events.
            stream_patience.mark_event();
            let payload = if flags & FLAG_COMPRESSED != 0 {
                gunzip(&payload)?
            } else {
                payload
            };
            super::connect::account_payload(&mut decoded_bytes, payload.len())?;
            if interrupt.load(Ordering::SeqCst) {
                return Err(Interrupted.into());
            }
            if flags & FLAG_END_STREAM != 0 {
                trailer_error(&payload)?;
                break 'read;
            }
            for emit in session.feed(&payload)? {
                *emitted = true;
                match emit {
                    Emit::Text(text) => {
                        if let Some(callback) = on_text.as_deref_mut()
                            && !callback(&text)
                        {
                            return Err(Interrupted.into());
                        }
                    }
                    Emit::Event(event) => {
                        if !on_event(&event) {
                            return Err(Interrupted.into());
                        }
                    }
                }
            }
        }
    }
    if !session.turn_ended && session.tool_calls.is_empty() {
        return Err(Classified::new(
            ErrorClass::Transient,
            "Cursor stream ended before the turn finished",
        )
        .into());
    }
    Ok(session.finish())
}

fn as_refs(headers: &[(String, String)]) -> Vec<(&str, &str)> {
    headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

/// Wraps a single `AgentClientMessage` field around an encoded payload.
fn client_message(field: u32, inner: &Enc) -> Vec<u8> {
    let mut out = Enc(Vec::new());
    out.message(field, inner);
    out.0
}

fn heartbeat_message() -> Vec<u8> {
    client_message(CLIENT_HEARTBEAT, &Enc(Vec::new()))
}

fn bidi_append_body(request_id: &str, seqno: u64, data: &[u8]) -> Vec<u8> {
    let mut id = Enc(Vec::new());
    id.string(1, request_id);
    let mut body = Enc(Vec::new());
    body.message(2, &id);
    body.uint(3, seqno);
    body.bytes(4, data);
    body.0
}

struct UplinkCtx {
    /// One agent per exchange: every append and heartbeat reuses its pooled connection.
    agent: ureq::Agent,
    url: String,
    token: String,
    headers: Vec<(String, String)>,
    request_id: String,
    interrupt: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    failure: Arc<Mutex<Option<anyhow::Error>>>,
}

/// Owns the thread that posts client messages in order and keeps the stream alive.
struct Uplink {
    tx: mpsc::Sender<Vec<u8>>,
    ctx_failure: Arc<Mutex<Option<anyhow::Error>>>,
    stop: Arc<AtomicBool>,
}

impl Uplink {
    fn start(ctx: UplinkCtx) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let ctx_failure = Arc::clone(&ctx.failure);
        let stop = Arc::clone(&ctx.stop);
        thread::Builder::new()
            .name("dial-cursor-uplink".to_owned())
            .spawn(move || uplink_loop(&rx, &ctx))
            .context("starting Cursor uplink thread")?;
        Ok(Self {
            tx,
            ctx_failure,
            stop,
        })
    }

    fn send(&self, bytes: Vec<u8>) -> Result<()> {
        if self.tx.send(bytes).is_err() {
            return Err(self
                .take_failure()
                .unwrap_or_else(|| anyhow!("Cursor uplink closed unexpectedly")));
        }
        Ok(())
    }

    fn take_failure(&self) -> Option<anyhow::Error> {
        self.ctx_failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }
}

impl Drop for Uplink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn uplink_loop(rx: &mpsc::Receiver<Vec<u8>>, ctx: &UplinkCtx) {
    let halted = || ctx.interrupt.load(Ordering::SeqCst) || ctx.stop.load(Ordering::SeqCst);
    let mut seqno = 0u64;
    let mut last_heartbeat = Instant::now();
    while !halted() {
        match rx.recv_timeout(UPLINK_POLL) {
            Ok(message) => {
                if let Err(error) = append(ctx, seqno, &message) {
                    fail(ctx, error);
                    return;
                }
                seqno += 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
            if let Err(error) = append(ctx, seqno, &heartbeat_message()) {
                fail(ctx, error);
                return;
            }
            seqno += 1;
            last_heartbeat = Instant::now();
        }
    }
}

fn fail(ctx: &UplinkCtx, error: anyhow::Error) {
    ctx.stop.store(true, Ordering::SeqCst);
    *ctx.failure
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error);
}

fn append(ctx: &UplinkCtx, seqno: u64, message: &[u8]) -> Result<()> {
    let body = bidi_append_body(&ctx.request_id, seqno, message);
    let timeout = APPEND_BASE_TIMEOUT_SECS + message.len().div_ceil(APPEND_BYTES_PER_SECOND) as u64;
    let mut headers = as_refs(&ctx.headers);
    headers.push(("content-type", "application/proto"));
    let mut response =
        super::send_prepared_on(&ctx.agent, &ctx.url, None, &body, timeout, &headers)?;
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        // Reading the (small) acknowledgement to its end returns the connection to the pool.
        super::read_bounded(response.body_mut().as_reader(), super::ERROR_EXCERPT_BYTES)
            .context("reading Cursor BidiAppend response")?;
        return Ok(());
    }
    let hints = super::retry::server_delay(response.headers());
    let bounded = super::read_bounded(response.body_mut().as_reader(), super::ERROR_EXCERPT_BYTES)
        .context("reading Cursor BidiAppend response")?;
    Err(http_failure(status, &bounded, Some(&ctx.token), hints))
}

/// Maps a Connect error code to a Dial error class. `None` for codes Dial does not classify.
fn connect_failure(code: &str, message: &str) -> Option<Classified> {
    let class = match code {
        "unavailable" | "deadline_exceeded" | "aborted" => ErrorClass::Transient,
        "resource_exhausted" => ErrorClass::RateLimited { retry_after: None },
        "unauthenticated" | "permission_denied" => ErrorClass::Auth,
        _ => return None,
    };
    Some(Classified::new(class, format!("Cursor {code}: {message}")))
}

/// End-of-stream frame: empty on success, or `{"error":{"code","message"}}`.
fn trailer_error(payload: &[u8]) -> Result<()> {
    if payload.is_empty() {
        return Ok(());
    }
    let value: Value =
        serde_json::from_slice(payload).context("Cursor end-of-stream frame is not JSON")?;
    let Some(error) = value.get("error") else {
        return Ok(());
    };
    let code = error["code"].as_str().unwrap_or("unknown");
    let message = error["message"].as_str().unwrap_or("");
    match connect_failure(code, message) {
        Some(classified) => Err(classified.into()),
        None => bail!("Cursor {code}: {message}"),
    }
}

/// Non-2xx response: a Connect JSON error body is classified by its code; anything else is a
/// plain HTTP error.
fn http_failure(
    status: u16,
    bounded: &super::Bounded,
    auth: Option<&str>,
    hints: impl Into<super::retry::ServerHints>,
) -> anyhow::Error {
    if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bounded.data)
        && let Some(code) = map.get("code").and_then(Value::as_str)
    {
        let message = map.get("message").and_then(Value::as_str).unwrap_or("");
        if let Some(classified) = connect_failure(code, message) {
            return classified.into();
        }
    }
    super::http_error(status, bounded, auth, hints)
}

fn is_image_part(part: &Value) -> bool {
    matches!(
        part["type"].as_str(),
        Some("image_url" | "image" | "input_image")
    )
}

/// Text of a message. Image parts become a placeholder: Cursor's root prompt messages carry
/// text only, and only the current user message can attach images (`selectedImages`).
fn text_of(content: &Value) -> Result<String> {
    match content {
        Value::Null => Ok(String::new()),
        Value::String(text) => Ok(text.clone()),
        Value::Array(parts) => {
            let mut text = String::new();
            for part in parts {
                let piece = match part["type"].as_str() {
                    Some("text") => part["text"].as_str().unwrap_or(""),
                    _ if is_image_part(part) => IMAGE_PLACEHOLDER,
                    other => bail!(
                        "Cursor accepts text and image input only; Dial received a {} part",
                        other.unwrap_or("non-text")
                    ),
                };
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(piece);
            }
            Ok(text)
        }
        _ => bail!("Cursor received message content in an unsupported shape"),
    }
}

/// A history message as a root prompt message, with image parts replaced by a text placeholder.
fn root_message(message: &Value) -> Value {
    let mut message = message.clone();
    if let Some(parts) = message["content"].as_array_mut() {
        for part in parts.iter_mut().filter(|part| is_image_part(part)) {
            *part = json!({"type": "text", "text": IMAGE_PLACEHOLDER});
        }
    }
    message
}

/// The current user message: its text, and its inline images as `SelectedImage`s
/// (`uuid` = 2, `mime_type` = 7, `data` = 8). An image Dial holds only by URL stays a placeholder.
fn user_turn(content: &Value) -> Result<(String, Vec<Enc>)> {
    let Value::Array(parts) = content else {
        return Ok((text_of(content)?, Vec::new()));
    };
    let mut text = String::new();
    let mut images = Vec::new();
    for part in parts {
        let inline = is_image_part(part)
            .then(|| {
                part["image_url"]["url"]
                    .as_str()
                    .or_else(|| part["image_url"].as_str())
                    .and_then(super::media::base64_data_url)
            })
            .flatten();
        if let Some((mime, data)) = inline {
            let bytes = STANDARD
                .decode(data)
                .context("Cursor image attachment is not valid base64")?;
            let mut image = Enc(Vec::new());
            image.string(2, &uuid_v4());
            image.string(7, mime);
            image.bytes(8, &bytes);
            images.push(image);
            continue;
        }
        let piece = text_of(&Value::Array(vec![part.clone()]))?;
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&piece);
    }
    Ok((text, images))
}

/// Builds the `AgentClientMessage` that starts the turn.
///
/// Prior messages (including system and developer messages) travel as JSON root prompt messages.
/// A trailing user message becomes the turn's user action; a trailing tool result resumes the turn.
fn run_request(req: &Chat, model: &str, conversation_id: &str) -> Result<Vec<u8>> {
    let (last, history) = req
        .messages
        .split_last()
        .context("Cursor request has no messages")?;
    for message in &req.messages {
        text_of(&message["content"])?;
    }
    let role = last["role"]
        .as_str()
        .context("Cursor message has no role")?;
    let (action, root_messages) = match role {
        "user" => {
            let (text, images) = user_turn(&last["content"])?;
            ensure!(
                !text.trim().is_empty() || !images.is_empty(),
                "Cursor needs a non-empty user message"
            );
            let mut user = Enc(Vec::new());
            user.string(1, &text);
            user.string(2, &uuid_v4());
            if !images.is_empty() {
                let mut context = Enc(Vec::new());
                for image in &images {
                    context.message(1, image);
                }
                user.message(3, &context);
            }
            let mut user_action = Enc(Vec::new());
            user_action.message(1, &user);
            let mut action = Enc(Vec::new());
            action.message(1, &user_action);
            (action, history)
        }
        "tool" => {
            let mut action = Enc(Vec::new());
            action.message(2, &Enc(Vec::new()));
            (action, req.messages.as_slice())
        }
        other => bail!(
            "Cursor cannot continue after a {other} message; send a user message or tool result"
        ),
    };
    let mut conversation = Enc(Vec::new());
    for message in root_messages {
        conversation.bytes(1, &serde_json::to_vec(&root_message(message))?);
    }
    let mut details = Enc(Vec::new());
    details.string(1, model);
    details.string(3, model);
    details.string(4, model);
    let mut requested = Enc(Vec::new());
    requested.string(1, model);
    let mut run = Enc(Vec::new());
    run.message(1, &conversation);
    run.message(2, &action);
    run.message(3, &details);
    run.message(9, &requested);
    run.string(5, conversation_id);
    Ok(client_message(CLIENT_RUN_REQUEST, &run))
}

/// Encodes each declared tool as an MCP tool definition served through the handoff.
fn tool_definitions(tools: &[Value]) -> Result<Vec<Vec<u8>>> {
    let mut out = Vec::with_capacity(tools.len());
    for tool in tools {
        let function = &tool["function"];
        let name = function["name"].as_str().unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let schema = function
            .get("parameters")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object"}));
        let mut def = Enc(Vec::new());
        def.string(1, name);
        def.string(2, function["description"].as_str().unwrap_or(""));
        def.bytes(3, &serde_json::to_vec(&schema)?);
        def.string(4, PROVIDER_IDENTIFIER);
        def.string(5, name);
        out.push(def.0);
    }
    Ok(out)
}

/// MCP argument values are JSON bytes; a string that itself holds a JSON object or array is parsed.
fn decode_arg(bytes: &[u8]) -> Value {
    let value = serde_json::from_slice::<Value>(bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()));
    if let Value::String(text) = &value
        && matches!(text.trim_start().chars().next(), Some('{' | '['))
        && let Ok(nested) = serde_json::from_str::<Value>(text)
    {
        return nested;
    }
    value
}

fn mcp_call(args: &Fields) -> Result<ToolCall> {
    let name = args.string(1);
    let tool_name = args.string(5);
    let tool = if tool_name.is_empty() {
        name
    } else {
        tool_name
    };
    let id = args.string(3);
    let mut arguments = Map::new();
    for entry in args.messages(2)? {
        arguments.insert(entry.string(1), decode_arg(entry.bytes(2).unwrap_or(&[])));
    }
    Ok(ToolCall {
        id: if id.is_empty() { uuid_v4() } else { id },
        name: tool,
        arguments: Value::Object(arguments),
        malformed_arguments: false,
    })
}

enum Emit {
    Text(String),
    Event(StreamEvent),
}

#[derive(Default, Clone, Copy)]
struct Usage {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    reasoning: u64,
}

/// Decodes server messages for one turn and produces the client replies.
struct Session<'s> {
    send: &'s SendFn<'s>,
    text: String,
    reasoning: String,
    tool_defs: Vec<Vec<u8>>,
    tool_calls: Vec<ToolCall>,
    blobs: HashMap<Vec<u8>, Vec<u8>>,
    usage: Option<Usage>,
    turn_ended: bool,
}

impl<'s> Session<'s> {
    fn new(send: &'s SendFn<'s>, tool_defs: Vec<Vec<u8>>) -> Self {
        Self {
            send,
            text: String::new(),
            reasoning: String::new(),
            tool_defs,
            tool_calls: Vec::new(),
            blobs: HashMap::new(),
            usage: None,
            turn_ended: false,
        }
    }

    fn feed(&mut self, payload: &[u8]) -> Result<Vec<Emit>> {
        let message = Fields::parse(payload)?;
        let mut out = Vec::new();
        if let Some(update) = message.message(SERVER_INTERACTION_UPDATE)? {
            self.interaction_update(&update, &mut out)?;
        } else if let Some(exec) = message.message(SERVER_EXEC)? {
            self.exec(&exec, &mut out)?;
        } else if let Some(kv) = message.message(SERVER_KV)? {
            self.kv(&kv)?;
        } else if let Some(query) = message.message(SERVER_INTERACTION_QUERY)? {
            self.interaction_query(&query)?;
        }
        Ok(out)
    }

    fn interaction_update(&mut self, update: &Fields, out: &mut Vec<Emit>) -> Result<()> {
        if let Some(delta) = update.message(1)? {
            let text = delta.string(1);
            if !text.is_empty() {
                self.text.push_str(&text);
                out.push(Emit::Text(text));
            }
        }
        if let Some(delta) = update.message(4)? {
            let text = delta.string(1);
            if !text.is_empty() {
                self.reasoning.push_str(&text);
                out.push(Emit::Event(StreamEvent::Reasoning(text)));
            }
        }
        if let Some(ended) = update.message(14)? {
            self.turn_ended = true;
            self.usage = Some(Usage {
                input: ended.uint(1),
                output: ended.uint(2),
                cache_read: ended.uint(3),
                cache_write: ended.uint(4),
                reasoning: ended.uint(5),
            });
            super::usage::capture(super::usage::Snapshot {
                input: ended.uint_opt(1),
                output: ended.uint_opt(2),
                cache_read: ended.uint_opt(3),
                cache_write: ended.uint_opt(4),
                reasoning: ended.uint_opt(5),
            });
        }
        Ok(())
    }

    fn exec(&mut self, exec: &Fields, out: &mut Vec<Emit>) -> Result<()> {
        let id = exec.uint(1) as u32;
        let exec_id = exec.string(15);
        if exec.message(10)?.is_some() {
            let mut context = Enc(Vec::new());
            for tool in &self.tool_defs {
                context.bytes(7, tool);
            }
            let mut success = Enc(Vec::new());
            success.message(1, &context);
            let mut result = Enc(Vec::new());
            result.message(1, &success);
            return self.reply_exec(id, &exec_id, 10, &result);
        }
        if let Some(args) = exec.message(11)? {
            let call = mcp_call(&args)?;
            let mut text = Enc(Vec::new());
            text.string(1, HANDOFF_TEXT);
            let mut content = Enc(Vec::new());
            content.message(1, &text);
            let mut success = Enc(Vec::new());
            success.message(1, &content);
            let mut result = Enc(Vec::new());
            result.message(1, &success);
            self.reply_exec(id, &exec_id, 11, &result)?;
            out.push(Emit::Event(StreamEvent::ToolCallComplete {
                index: self.tool_calls.len() as u64,
                id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.to_string(),
            }));
            self.tool_calls.push(call);
            return Ok(());
        }
        self.reply_unserved(id)
    }

    fn reply_exec(&self, id: u32, exec_id: &str, field: u32, result: &Enc) -> Result<()> {
        let mut exec = Enc(Vec::new());
        exec.uint(1, u64::from(id));
        if !exec_id.is_empty() {
            exec.string(15, exec_id);
        }
        exec.message(field, result);
        (self.send)(client_message(CLIENT_EXEC, &exec))
    }

    /// Throws the exec back to the server with an explanation, then closes the stream.
    fn reply_unserved(&self, id: u32) -> Result<()> {
        let mut throw = Enc(Vec::new());
        throw.uint(1, u64::from(id));
        throw.string(2, UNSERVED_EXEC);
        throw.string(4, "exec_variant_unsupported");
        let mut control = Enc(Vec::new());
        control.message(2, &throw);
        (self.send)(client_message(CLIENT_CONTROL, &control))?;
        let mut close = Enc(Vec::new());
        close.uint(1, u64::from(id));
        let mut control = Enc(Vec::new());
        control.message(1, &close);
        (self.send)(client_message(CLIENT_CONTROL, &control))
    }

    fn kv(&mut self, kv: &Fields) -> Result<()> {
        let mut message = Enc(Vec::new());
        message.uint(1, kv.uint(1));
        if let Some(args) = kv.message(2)? {
            let key = args.bytes(1).unwrap_or(&[]).to_vec();
            let mut found = Enc(Vec::new());
            if let Some(data) = self.blobs.get(&key) {
                found.bytes(1, data);
            }
            message.message(2, &found);
        } else if let Some(args) = kv.message(3)? {
            let key = args.bytes(1).unwrap_or(&[]).to_vec();
            let data = args.bytes(2).unwrap_or(&[]).to_vec();
            self.blobs.insert(key, data);
            message.message(3, &Enc(Vec::new()));
        } else {
            return Ok(());
        }
        (self.send)(client_message(CLIENT_KV, &message))
    }

    /// Rejects Cursor-hosted prompts Dial does not approve. VM setup is left unanswered because
    /// Dial has no environment to offer and the protocol has no rejection shape for it.
    fn interaction_query(&self, query: &Fields) -> Result<()> {
        let id = query.uint(1);
        let mut field = None;
        for candidate in QUERY_APPROVAL_FIELDS.into_iter().chain([
            QUERY_ASK_QUESTION,
            QUERY_CREATE_PLAN,
            QUERY_SETUP_VM,
        ]) {
            if query.message(candidate)?.is_some() {
                field = Some(candidate);
                break;
            }
        }
        let body = match field {
            Some(QUERY_SETUP_VM) | None => return Ok(()),
            Some(QUERY_ASK_QUESTION) => {
                let mut rejected = Enc(Vec::new());
                rejected.string(1, UNAPPROVED_REQUEST);
                let mut result = Enc(Vec::new());
                result.message(3, &rejected);
                let mut body = Enc(Vec::new());
                body.message(1, &result);
                body
            }
            Some(QUERY_CREATE_PLAN) => {
                let mut error = Enc(Vec::new());
                error.string(1, UNAPPROVED_REQUEST);
                let mut result = Enc(Vec::new());
                result.message(2, &error);
                let mut body = Enc(Vec::new());
                body.message(1, &result);
                body
            }
            Some(_) => {
                let mut rejected = Enc(Vec::new());
                rejected.string(1, UNAPPROVED_REQUEST);
                let mut body = Enc(Vec::new());
                body.message(2, &rejected);
                body
            }
        };
        let Some(field) = field else { return Ok(()) };
        let mut response = Enc(Vec::new());
        response.uint(1, id);
        response.message(field, &body);
        (self.send)(client_message(CLIENT_INTERACTION_RESPONSE, &response))
    }

    fn finish(self) -> Reply {
        let finish_reason = if self.tool_calls.is_empty() {
            "stop"
        } else {
            "tool_calls"
        };
        let usage = self.usage;
        Reply {
            text: self.text,
            tool_calls: self.tool_calls,
            finish_reason: finish_reason.to_owned(),
            prompt_tokens: usage.map(|u| u.input),
            completion_tokens: usage.map(|u| u.output),
            reasoning: self.reasoning,
            reasoning_tokens: usage.map(|u| u.reasoning),
            cached_prompt_tokens: usage.map(|u| u.cache_read),
            cache_creation_tokens: usage.map(|u| u.cache_write),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests;
