//! A small multiplexing ACP client for one `agy acp` process per workspace.
//!
//! One reader thread routes each line: responses to the waiting request, and session
//! notifications and agent-to-client requests to that session's channel. A prompt's final
//! response is routed to its session channel too, so a turn reads a single ordered stream.
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// ACP protocol version Dial speaks.
const PROTOCOL_VERSION: u64 = 1;
/// Bound on control requests (initialize, session/new, set_model).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Last stderr bytes kept for failure messages.
const STDERR_TAIL: usize = 4096;
const INSTALL_HINT: &str = "Antigravity CLI (`agy`) is not installed. Install it with `curl -fsSL https://antigravity.google/cli/install.sh | bash`, or set DIAL_AGY_PATH";
const SIGN_IN_HINT: &str =
    "Sign in to Antigravity first: run `agy` once in a terminal (or `agy acp --login`)";

#[derive(Debug)]
pub(super) enum Message {
    Response {
        id: u64,
        result: std::result::Result<Value, Value>,
    },
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
}

struct Shared {
    stdin: Mutex<ChildStdin>,
    responses: Mutex<HashMap<u64, Sender<Message>>>,
    routes: Mutex<HashMap<String, Sender<Message>>>,
    alive: AtomicBool,
    stderr: Mutex<String>,
}

pub(super) struct Client {
    shared: Arc<Shared>,
    child: Mutex<Child>,
    next: AtomicU64,
    /// Completed prompts per session.
    prompts: Mutex<HashMap<String, u64>>,
}

pub(super) struct Session {
    pub id: String,
    pub updates: Receiver<Message>,
    pub model: Option<String>,
    pub mode: Option<SessionMode>,
}

/// A session that advertises Auto can use it only while Dial permits it.
pub(super) struct SessionMode {
    manual: Option<String>,
    current_auto: Option<bool>,
}

impl SessionMode {
    pub(super) fn from_session(result: &Value) -> Option<Self> {
        let modes = &result["modes"];
        let initial = modes["currentModeId"].as_str()?.to_owned();
        let available = modes["availableModes"].as_array()?;
        let has = |id: &str| available.iter().any(|mode| mode["id"] == id);
        has("auto").then(|| Self {
            current_auto: Some(initial == "auto"),
            // When `agy` starts in Auto, use its advertised default for the restrictive tier.
            manual: if initial != "auto" {
                Some(initial)
            } else {
                has("default").then(|| "default".to_owned())
            },
        })
    }

    pub(super) fn sync(
        &mut self,
        enable_auto: bool,
        mut set_mode: impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        if self.current_auto != Some(enable_auto) {
            let target = if enable_auto {
                "auto"
            } else {
                self.manual
                    .as_deref()
                    .context("agy acp has no known manual approval mode")?
            };
            // A timed-out request may still have changed the CLI's mode.
            self.current_auto = None;
            set_mode(target)?;
            self.current_auto = Some(enable_auto);
        }
        Ok(())
    }
}

static CLIENTS: LazyLock<Mutex<HashMap<PathBuf, Arc<Client>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Client {
    /// The live `agy acp` process for `cwd`, started and initialized on first use.
    pub(super) fn for_workspace(cwd: &Path) -> Result<Arc<Client>> {
        let mut clients = lock(&CLIENTS);
        if let Some(client) = clients.get(cwd).filter(|client| client.alive()) {
            return Ok(Arc::clone(client));
        }
        let client = Arc::new(Self::spawn(cwd)?);
        clients.insert(cwd.to_path_buf(), Arc::clone(&client));
        Ok(client)
    }

    fn spawn(cwd: &Path) -> Result<Client> {
        let binary = super::binary().context(INSTALL_HINT)?;
        let mut child = Command::new(&binary)
            .arg("acp")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {} acp", binary.display()))?;
        let stdin = child.stdin.take().context("agy acp has no stdin")?;
        let stdout = child.stdout.take().context("agy acp has no stdout")?;
        let stderr = child.stderr.take().context("agy acp has no stderr")?;
        let shared = Arc::new(Shared {
            stdin: Mutex::new(stdin),
            responses: Mutex::new(HashMap::new()),
            routes: Mutex::new(HashMap::new()),
            alive: AtomicBool::new(true),
            stderr: Mutex::new(String::new()),
        });
        let reader = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("agy-acp-read".into())
            .spawn(move || read_loop(&reader, stdout))?;
        let tail = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("agy-acp-stderr".into())
            .spawn(move || stderr_loop(&tail, stderr))?;
        let client = Client {
            shared,
            child: Mutex::new(child),
            next: AtomicU64::new(1),
            prompts: Mutex::new(HashMap::new()),
        };
        let init = client.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                "clientInfo": {"name": "dial", "version": env!("CARGO_PKG_VERSION")},
            }),
        )?;
        ensure!(
            init["protocolVersion"].as_u64() == Some(PROTOCOL_VERSION),
            "agy acp speaks ACP version {}, Dial speaks {PROTOCOL_VERSION}",
            init["protocolVersion"]
        );
        Ok(client)
    }

    pub(super) fn alive(&self) -> bool {
        self.shared.alive.load(Ordering::SeqCst)
    }

    /// `: <stderr tail>` when the process wrote something, for error messages.
    pub(super) fn failure(&self) -> String {
        let tail = lock(&self.shared.stderr);
        let tail = tail.trim();
        if tail.is_empty() {
            String::new()
        } else {
            format!(": {tail}")
        }
    }

    fn send(&self, value: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        let mut stdin = lock(&self.shared.stdin);
        let written = stdin.write_all(&line).and_then(|()| stdin.flush());
        if let Err(error) = written {
            self.shared.alive.store(false, Ordering::SeqCst);
            bail!("agy acp is not accepting input ({error}){}", self.failure());
        }
        Ok(())
    }

    /// Send a request whose response goes to `sink` (`None`: response is dropped).
    fn call(&self, method: &str, params: Value, sink: Option<Sender<Message>>) -> Result<u64> {
        ensure!(self.alive(), "agy acp has exited{}", self.failure());
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        if let Some(sink) = sink {
            lock(&self.shared.responses).insert(id, sink);
        }
        let sent =
            self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        if sent.is_err() {
            lock(&self.shared.responses).remove(&id);
        }
        sent.map(|()| id)
    }

    /// A control request answered within [`REQUEST_TIMEOUT`].
    pub(super) fn request(&self, method: &str, params: Value) -> Result<Value> {
        let (sink, responses) = mpsc::channel();
        let id = self.call(method, params, Some(sink))?;
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match responses.recv_timeout(left) {
                Ok(Message::Response { result, .. }) => {
                    return result.map_err(|error| anyhow!(describe_error(&error)));
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    lock(&self.shared.responses).remove(&id);
                    bail!("agy acp did not answer `{method}` in time");
                }
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("agy acp exited during `{method}`{}", self.failure())
                }
            }
        }
    }

    /// Open a session in `cwd` and subscribe to its updates.
    pub(super) fn new_session(&self, cwd: &Path) -> Result<Session> {
        let result = self.request(
            "session/new",
            json!({"cwd": cwd.to_string_lossy(), "mcpServers": []}),
        )?;
        let session = result["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .context("agy acp returned a session without an id")?
            .to_owned();
        let (sink, updates) = mpsc::channel();
        lock(&self.shared.routes).insert(session.clone(), sink);
        let model = result["models"]["currentModelId"]
            .as_str()
            .map(str::to_owned);
        Ok(Session {
            id: session,
            updates,
            model,
            mode: SessionMode::from_session(&result),
        })
    }

    /// Start a prompt; its final response arrives on the session's update stream.
    pub(super) fn start_prompt(&self, session: &str, prompt: Vec<Value>) -> Result<u64> {
        let sink = lock(&self.shared.routes)
            .get(session)
            .cloned()
            .context("agy acp session is closed")?;
        self.call(
            "session/prompt",
            json!({"sessionId": session, "prompt": prompt}),
            Some(sink),
        )
    }

    pub(super) fn prompts(&self, session: &str) -> u64 {
        lock(&self.prompts).get(session).copied().unwrap_or(0)
    }

    pub(super) fn prompt_finished(&self, session: &str) {
        *lock(&self.prompts).entry(session.to_owned()).or_default() += 1;
    }

    pub(super) fn respond(&self, id: &Value, result: Value) {
        let _ = self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub(super) fn respond_error(&self, id: &Value, code: i64, message: &str) {
        let _ = self.send(
            &json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        );
    }

    pub(super) fn cancel(&self, session: &str) {
        let _ = self.send(
            &json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}}),
        );
    }

    /// Best-effort close; the response is not awaited.
    pub(super) fn close_session(&self, session: &str) {
        lock(&self.shared.routes).remove(session);
        lock(&self.prompts).remove(session);
        let _ = self.call("session/close", json!({"sessionId": session}), None);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn read_loop(shared: &Shared, stdout: impl Read) {
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        dispatch(shared, message);
    }
    shared.alive.store(false, Ordering::SeqCst);
    lock(&shared.responses).clear();
    lock(&shared.routes).clear();
}

fn dispatch(shared: &Shared, mut message: Value) {
    let Some(method) = message["method"].as_str().map(str::to_owned) else {
        let Some(id) = message["id"].as_u64() else {
            return;
        };
        let result = match message.get_mut("error") {
            Some(error) => Err(error.take()),
            None => Ok(message["result"].take()),
        };
        if let Some(sink) = lock(&shared.responses).remove(&id) {
            let _ = sink.send(Message::Response { id, result });
        }
        return;
    };
    let params = message["params"].take();
    let route = params["sessionId"]
        .as_str()
        .and_then(|session| lock(&shared.routes).get(session).cloned());
    let id = message.get("id").filter(|id| !id.is_null()).cloned();
    let delivered = match (&route, id.clone()) {
        (Some(route), Some(id)) => route
            .send(Message::Request {
                id,
                method: method.clone(),
                params,
            })
            .is_ok(),
        (Some(route), None) => route.send(Message::Notification { method, params }).is_ok(),
        (None, _) => false,
    };
    if !delivered && let Some(id) = id {
        // A request no session is reading must still be answered, or `agy` waits forever.
        let reply = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no Dial session is handling this request"}});
        if let Ok(mut line) = serde_json::to_vec(&reply) {
            line.push(b'\n');
            let mut stdin = lock(&shared.stdin);
            let _ = stdin.write_all(&line).and_then(|()| stdin.flush());
        }
    }
}

fn stderr_loop(shared: &Shared, stderr: impl Read) {
    for line in BufReader::new(stderr).lines() {
        let Ok(line) = line else { break };
        let mut tail = lock(&shared.stderr);
        tail.push_str(&line);
        tail.push('\n');
        if tail.len() > STDERR_TAIL {
            let mut cut = tail.len() - STDERR_TAIL;
            while !tail.is_char_boundary(cut) {
                cut += 1;
            }
            tail.drain(..cut);
        }
    }
}

/// A user-facing message for an ACP error object.
pub(super) fn describe_error(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("request failed");
    let detail = error["data"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| error["data"]["details"].as_str().map(str::to_owned))
        .filter(|detail| !detail.is_empty() && detail != message);
    let mut text = format!("Antigravity CLI: {message}");
    if let Some(detail) = detail {
        text.push_str(&format!(" ({detail})"));
    }
    if message
        .to_ascii_lowercase()
        .contains("authentication required")
    {
        text.push_str(&format!(". {SIGN_IN_HINT}"));
    }
    text
}

/// A JSON-RPC id as a short token usable inside a tool-call id.
pub(super) fn request_key(id: &Value) -> String {
    let raw = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
    raw.chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(64)
        .collect()
}
