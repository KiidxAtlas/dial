//! The agent loop end to end against a scripted OpenAI-compatible server (no real model).
use dial::{
    agent::{Agent, Decision, TurnOutcome, Ui, make_backend},
    config::paths::Layout,
    config::types::{Config, VerificationCommand},
    runtime::tool_output::ToolOutput,
    storage::session::{Session, SessionMeta},
    storage::store::Store,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

mod application_monitoring;
mod behavioral_checks;
mod child_recovery;
mod compaction;
mod completion_routes;
mod context_window;
mod delegation;
mod edit_completion;
mod experience;
mod extensions;
mod finish;
mod focused_checks;
#[cfg(target_os = "macos")]
mod idle_sleep;
mod images;
mod investigation;
mod length_recovery;
mod live_workers;
mod loop_recovery;
mod model_routing;
mod permissions;
mod project_context;
mod reply_recovery;
mod request_history;
mod scheduling_measurements;
mod semantic_memory;
mod semantic_search;
mod session_recovery;
mod steering;
#[cfg(unix)]
mod stop_hooks;
mod subagent_batches;
mod subagent_permissions;
mod todos;
mod tool_batches;
mod tool_catalog;
mod tool_protocol;
mod tool_recovery;
mod training;
mod turn_admission;
mod turn_limits;

fn system_text(request: &Value) -> String {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "system")
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn first_user(request: &Value) -> &Value {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "user")
        .unwrap()
}

enum Reply {
    Http(u16, &'static str),
    Text(&'static str),
    Say(String),
    MeasuredSay(String, u64),
    Call(&'static str, Value),
    IdentifiedCall(&'static str, Value, String),
    NarratedCall(&'static str, &'static str, Value),
    RawCall(&'static str, String),
    DroppedCall,
    Calls(Vec<(&'static str, Value)>),
    Cut,
    LengthCall(&'static str, Value),
    Think { reasoning: String, pause: Duration },
}

const ONE_SHOT_NOTICE_KINDS: [&str; 7] = [
    "latest_user_request",
    "runtime_limits",
    "workspace_vcs",
    "active_jobs",
    "date_rollover",
    "session_mode",
    "client_context",
];

/// Request-local contract/task guidance and the request-tail latest-user note are deliberately
/// outside the reusable history prefix.
fn conversation_messages(request: &Value) -> Vec<Value> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| {
            // One-shot notes ride at the request tail and are re-derived each request (runtime
            // limits, VCS snapshot, running jobs, date rollover, mode and client context); the
            // provider request carries no marker for them, so match by kind.
            !(message["role"] == "user"
                && message["content"].as_str().is_some_and(|text| {
                    text.contains("[Current executable tool contract]")
                        || ONE_SHOT_NOTICE_KINDS
                            .iter()
                            .any(|kind| text.contains(&format!("<dial-notice kind=\"{kind}\">")))
                }))
        })
        .cloned()
        .collect()
}

/// Serves the scripted replies in order (SSE when the client streams) and records every request.
struct Scripted {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

fn serve(script: Vec<Reply>) -> Scripted {
    serve_with(script, None, None)
}

fn serve_authenticated(script: Vec<Reply>, token: Option<&'static str>) -> Scripted {
    serve_with(script, token, None)
}

/// `lm_context`: behave like LM Studio, reporting the model as loaded with this context window.
fn serve_with(
    script: Vec<Reply>,
    token: Option<&'static str>,
    lm_context: Option<u32>,
) -> Scripted {
    let script = Mutex::new(script.into_iter());
    serve_fn(
        Arc::new(move |_| {
            script
                .lock()
                .next()
                .unwrap_or(Reply::Text("(script exhausted)"))
        }),
        token,
        lm_context,
    )
}

/// Picks each chat reply from the request itself, so clients that arrive concurrently (parallel
/// subagents) get the right answer in any order. Every connection is served on its own thread.
type Choose = Arc<dyn Fn(&Value) -> Reply + Send + Sync>;

// Parallel tests each hold sockets, databases and child pipes, which macOS's default descriptor
// limit does not cover.
use dial::llm::fake::raise_fd_limit;

fn serve_fn(choose: Choose, token: Option<&'static str>, lm_context: Option<u32>) -> Scripted {
    raise_fd_limit();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let (choose, seen) = (choose.clone(), seen.clone());
            thread::spawn(move || answer(stream, &choose, &seen, token, lm_context));
        }
    });
    Scripted { url, requests }
}

fn answer(
    mut stream: TcpStream,
    choose: &Choose,
    seen: &Mutex<Vec<Value>>,
    token: Option<&str>,
    lm_context: Option<u32>,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut length = 0usize;
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap_or(0);
    let mut authorization = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap();
        }
        if line.to_ascii_lowercase().starts_with("authorization:") {
            authorization = line
                .split_once(':')
                .map(|(_, value)| value.trim().to_owned());
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).unwrap();
    // Metadata probes (including Ollama/Osaurus POSTs) must never consume a chat reply.
    if request_line.starts_with("GET ") || request_line.starts_with("POST /api/show ") {
        let (code, payload) = match lm_context {
            Some(context) if request_line.contains("/api/v0/models/") => (
                200,
                json!({
                "id":"scripted","object":"model","type":"llm","state":"loaded",
                "max_context_length":1_048_576,"loaded_context_length":context})
                .to_string(),
            ),
            _ => (404, "{\"error\":\"not found\"}".to_owned()),
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
            payload.len()
        );
        return;
    }
    if token.is_some_and(|token| authorization.as_deref() != Some(&format!("Bearer {token}"))) {
        write!(
            stream,
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        return;
    }
    let request: Value = serde_json::from_slice(&body).unwrap();
    let streaming = request["stream"] == true;
    seen.lock().push(request.clone());
    if std::env::var("DIAL_TRACE").is_ok() {
        let msgs = request["messages"].as_array().cloned().unwrap_or_default();
        for m in msgs.iter().skip(msgs.len().saturating_sub(4)) {
            let c = m["content"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| m.to_string());
            eprintln!(
                "TRACE req#{} {}: {}",
                seen.lock().len() - 1,
                m["role"],
                c.chars().take(160).collect::<String>().replace('\n', " | ")
            );
        }
    }
    let say = |text: &str| (json!({"role":"assistant","content":text}), "stop");
    let mut measured_prompt = None;
    let (delta, finish) = match choose(&request) {
        Reply::Http(code, message) => {
            let payload = json!({"error":{"message":message}}).to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            return;
        }
        Reply::Think { reasoning, pause } => {
            assert!(streaming);
            // A stalled token counter distinguishes silence from an unannounced buffered call.
            let first = format!(
                "data: {}\n\ndata: {}\n\n",
                json!({"choices":[{"index":0,"delta":{"reasoning_content":reasoning},"finish_reason":null}]}),
                json!({"dial_progress":{"phase":"generating","output_tokens":1}})
            );
            // A fully formed write appears later in the cancelled response; it must never run.
            let tail = format!(
                "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"late","type":"function","function":{"name":"write","arguments":json!({"path":"gate-leak.txt","content":"must not run"}).to_string()}}]},"finish_reason":null}]}),
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]})
            );
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{first}",
                first.len() + tail.len()
            );
            let _ = stream.flush();
            thread::sleep(pause);
            let _ = write!(stream, "{tail}");
            return;
        }
        Reply::Text(t) => say(t),
        Reply::Say(t) => say(&t),
        Reply::MeasuredSay(text, tokens) => {
            measured_prompt = Some(tokens);
            say(&text)
        }
        Reply::Cut => (json!({"role":"assistant","content":""}), "length"),
        Reply::LengthCall(name, args) => (
            json!({"role":"assistant","tool_calls":[{"index":0,"id":"cut_call","type":"function",
            "function":{"name":name,"arguments":args.to_string()}}]}),
            "length",
        ),
        Reply::Call(name, args) => (
            json!({"role":"assistant","tool_calls":[{"index":0,"id":"call_1","type":"function",
            "function":{"name":name,"arguments":args.to_string()}}]}),
            "tool_calls",
        ),
        Reply::IdentifiedCall(name, args, id) => (
            json!({"role":"assistant","tool_calls":[{"index":0,"id":id,"type":"function",
            "function":{"name":name,"arguments":args.to_string()}}]}),
            "tool_calls",
        ),
        Reply::NarratedCall(text, name, args) => (
            json!({"role":"assistant","content":text,"tool_calls":[{"index":0,"id":"call_1","type":"function",
            "function":{"name":name,"arguments":args.to_string()}}]}),
            "tool_calls",
        ),
        Reply::DroppedCall => (json!({"role":"assistant","content":null}), "tool_calls"),
        Reply::RawCall(name, raw) => (
            json!({"role":"assistant","tool_calls":[{"index":0,"id":"call_1","type":"function",
            "function":{"name":name,"arguments":raw}}]}),
            "tool_calls",
        ),
        Reply::Calls(calls) => (
            json!({"role":"assistant","tool_calls":calls.into_iter().enumerate().map(|(index,(name,args))|
            json!({"index":index,"id":format!("call_{index}"),"type":"function","function":{"name":name,"arguments":args.to_string()}})).collect::<Vec<_>>()}),
            "tool_calls",
        ),
    };
    // Report what a real provider would: the request's own size, at the estimator's rate of about four bytes per token.
    let prompt_tokens = measured_prompt.unwrap_or(body.len() as u64 / 4);
    let usage = json!({"prompt_tokens":prompt_tokens,"completion_tokens":5,"total_tokens":prompt_tokens + 5});
    let (kind, payload) = if streaming {
        let chunk = |c: Value| format!("data: {c}\n\n");
        (
            "text/event-stream",
            format!(
                "{}{}{}data: [DONE]\n\n",
                chunk(json!({"choices":[{"index":0,"delta":delta,"finish_reason":null}]})),
                chunk(json!({"choices":[{"index":0,"delta":{},"finish_reason":finish}]})),
                chunk(json!({"choices":[],"usage":usage}))
            ),
        )
    } else {
        (
            "application/json",
            json!({"choices":[{"index":0,"message":delta,"finish_reason":finish}],"usage":usage})
                .to_string(),
        )
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
        payload.len()
    );
}

struct Env {
    _home: tempfile::TempDir,
    project: tempfile::TempDir,
    layout: Layout,
    config: Config,
}

/// Tests that run real `bash` need `sandbox-exec`, which macOS cannot nest. Skip (with a note) only
/// when this process is itself sandboxed; everywhere else the test must really run.
fn skip_without_sandbox() -> bool {
    let nested = dial::tools::sandbox::already_sandboxed();
    if nested {
        eprintln!("skipping: already inside a sandbox, which macOS cannot nest");
    }
    nested
}

fn env(url: &str, approval: &str) -> Env {
    raise_fd_limit();
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    // TMPDIR may live inside the checkout. Bound instruction discovery at the fixture,
    // rather than inheriting the developer's enclosing repository guidance.
    std::fs::create_dir(project.path().join(".git")).unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().join("dial")).unwrap();
    let overlay: toml::Table = toml::from_str(&format!(
        "model = \"scripted\"\napproval = \"{approval}\"\nintegrations = []\n[edit]\nmode = \"hashline\"\n[endpoint]\nbase_url = \"{url}\"\n[sandbox]\nmode = \"strict\"\n")).unwrap();
    let mut config = Config::load(&layout, Some(overlay)).unwrap();
    // Most scripted providers test one agent task, not the separate architecture maintenance call.
    config.codebase.synthesize_architecture = false;
    config.codebase.architecture_model.clear(); // Scripted architecture tests use their configured HTTP provider.
    // Scripted fixtures deliberately call named tools without discovery. Economy selection
    // gets explicit coverage below; unrelated approval/worker tests keep their original toolbox.
    config.assistance.compact_tools = false;
    // The scripted server is on loopback, so it counts as a local model. These fixtures exercise
    // the guarded loop that hosted routes always get.
    config.assistance.local.guards = true;
    // These tests cover the full offer; the short local default has its own unit tests.
    config.assistance.local.simple = false;
    Env {
        _home: home,
        project,
        layout,
        config,
    }
}

#[derive(Default)]
struct Recorder {
    text: String,
    calls: Vec<String>,
    approvals: Vec<String>,
    summaries: Vec<String>,
    notices: Vec<String>,
    roles: Vec<String>,
    images: Vec<Value>,
    results: Vec<(String, String, bool)>,
    deny: bool,
}

impl Ui for Recorder {
    // Bookkeeping the TUI hides still counts as observed output for these tests.
    fn diagnostic(&mut self, message: &str) {
        self.notices.push(message.to_owned());
    }
    fn text_delta(&mut self, text: &str) {
        self.text.push_str(text);
    }
    fn tool_call(&mut self, name: &str, _: &str) {
        self.calls.push(name.into());
    }
    fn tool_result(&mut self, name: &str, output: &ToolOutput) {
        self.results
            .push((name.into(), output.text.clone(), output.is_error));
    }
    fn notice(&mut self, message: &str) {
        self.notices.push(message.into());
    }
    fn image(&mut self, reference: &Value) {
        self.images.push(reference.clone());
    }
    fn role(&mut self, role: &str, _: &str) {
        self.roles.push(role.into());
    }
    fn approve(&mut self, tool: &str, summary: &str) -> Decision {
        self.approvals.push(tool.into());
        self.summaries.push(summary.into());
        if self.deny {
            Decision::Deny
        } else {
            Decision::Allow
        }
    }
}

fn agent<'a>(
    e: &'a Env,
    _backend: &'a mut dial::llm::provider::Backend,
    store: Option<&'a Store>,
) -> Agent<'a> {
    agent_with(e, store, Arc::new(AtomicBool::new(false)))
}

fn agent_with<'a>(e: &'a Env, store: Option<&'a Store>, interrupt: Arc<AtomicBool>) -> Agent<'a> {
    let mut session = Session::create(
        &e.layout,
        SessionMeta {
            model: "scripted".into(),
        },
    )
    .unwrap();
    if e.config
        .harness
        .tools
        .iter()
        .any(|tool| tool.as_str() == "task")
    {
        // Delegation tests opt in to `task`; the lazy tool gate otherwise withholds it.
        session
            .set_control_state(json!({"enabled_tools": ["task"]}))
            .unwrap();
    }
    let backend = make_backend(&e.config).unwrap();
    Agent::interactive(
        &e.config,
        backend,
        e.layout.clone(),
        session,
        None,
        store,
        interrupt,
    )
    .unwrap()
}

fn open_todo() -> Reply {
    Reply::Call(
        "plan",
        json!({"action":"create","tasks":[{"content":"create and verify marker","status":"in_progress"}]}),
    )
}

fn close_todo() -> Reply {
    Reply::Call("plan", json!({"action":"update","op":"done"}))
}

fn with_subagent_role(e: &mut Env, url: &str) {
    // Route child roles without consuming their scripts for independent completion review.
    // Review behavior has its own explicitly configured provider fixtures.
    e.config.verification.review.enabled = Some(false);
    // Specialist assignments win; implementation workers use the task role.
    for role in ["main", "task", "small", "tester", "coach"] {
        e.config.model_roles.insert(
            role.into(),
            dial::llm::model_config::ModelSelection {
                provider: "reviewer".into(),
                model: "side-model".into(),
                base_url: Some(url.into()),
                ..Default::default()
            },
        );
    }
}

fn offers_action(request: &Value, family: &str, action: &str) -> bool {
    request["tools"].as_array().is_some_and(|tools| {
        tools.iter().any(|tool| {
            tool["function"]["name"] == family
                && tool
                    .pointer("/function/parameters/properties/action/enum")
                    .and_then(Value::as_array)
                    .is_some_and(|actions| actions.iter().any(|value| value == action))
        })
    })
}

fn tool_names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
        .collect()
}

/// The assignment a subagent was started with: the text after `Assignment:` in its first user
/// message, which is the brief (parent background and shared context precede it).
fn prompt_of(request: &Value) -> String {
    let brief = first_user(request)["content"].as_str().unwrap_or_default();
    brief
        .rsplit_once("Assignment:\n")
        .map_or(brief, |(_, task)| task)
        .to_owned()
}

fn has_tool_result(request: &Value) -> bool {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["role"] == "tool")
}

/// What the parent's second request carried back from its `task` call: the worker's answer,
/// without the controller-acceptance suffix that rendered task results carry or the trailing
/// `[elapsed …]` wall-time note every timed tool result ends with.
fn task_result(main: &Scripted) -> String {
    let requests = main.requests.lock();
    let messages = requests[1]["messages"].as_array().unwrap();
    let content = messages
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .and_then(|m| m["content"].as_str())
        .unwrap();
    strip_controller_acceptance(strip_elapsed(content))
}

/// Remove the trailing `\n[elapsed …]` note the parent appends to timed tool results.
fn strip_elapsed(content: &str) -> &str {
    content
        .rsplit_once("\n[elapsed ")
        .filter(|(_, note)| note.ends_with(']') && !note.contains('\n'))
        .map_or(content, |(body, _)| body)
}

/// Remove every `[Controller acceptance: {...}]` suffix (one per rendered job) and keep the rest.
fn strip_controller_acceptance(content: &str) -> String {
    const START: &str = "\n\n[Controller acceptance: ";
    let mut out = String::new();
    let mut rest = content;
    while let Some(at) = rest.find(START) {
        out.push_str(&rest[..at]);
        let tail = &rest[at + START.len()..];
        let end = tail
            .find("}]")
            .unwrap_or_else(|| panic!("unterminated acceptance suffix: {content}"));
        rest = &tail[end + 2..];
    }
    out.push_str(rest);
    out
}

fn run_turn(e: &Env, ui: &mut Recorder) -> dial::agent::TurnReport {
    let mut backend = make_backend(&e.config).unwrap();
    agent(e, &mut backend, None).turn("delegate", ui).unwrap()
}

// Keep these two platform contract selectors at agent:: scope.
#[test]
fn denied_and_readonly_mutations_never_touch_files() {
    for (mode, deny, approvals) in [
        ("ask", true, &["write"][..]),
        ("readonly", false, &[]),
        ("readonly", true, &[]),
    ] {
        let server = serve(vec![
            Reply::Call("write", json!({"path": "out.txt", "content": "x"})),
            Reply::Text("I could not write it."),
        ]);
        let e = env(&server.url, mode);
        let mut backend = make_backend(&e.config).unwrap();
        let mut a = agent(&e, &mut backend, None);
        let mut ui = Recorder {
            deny,
            ..Recorder::default()
        };
        let report = a.turn("write out.txt", &mut ui).unwrap();
        assert_eq!(report.text, "I could not write it.");
        assert!(
            !e.project.path().join("out.txt").exists(),
            "{mode}: file must not exist"
        );
        assert_eq!(ui.approvals, approvals, "{mode}: deny={deny}");
        let followup = &server.requests.lock()[1];
        assert!(
            followup["messages"].to_string().contains("denied"),
            "{mode}: model must be told"
        );
    }
}

#[test]
fn read_is_anchored_and_an_approved_write_is_undone_by_rollback() {
    let server = serve(vec![
        Reply::Call("read", json!({"path": "f.txt"})),
        Reply::Call("write", json!({"path": "f.txt", "content": "changed\n"})),
        Reply::Text("done"),
    ]);
    let mut e = env(&server.url, "ask");
    // File handles are off on the local-model profile; this asserts the hosted contract.
    e.config.assistance.local.enabled = false;
    let original = b"one\r\ntwo\r\n";
    std::fs::write(e.project.path().join("f.txt"), original).unwrap();
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    a.turn("rewrite f.txt", &mut ui).unwrap();
    let read_result = server.requests.lock()[1]["messages"].to_string();
    assert!(
        read_result.contains("[@f1#") && read_result.contains("1:one"),
        "anchored read output: {read_result}"
    );
    assert_eq!(
        ui.approvals,
        ["write"],
        "read needs no approval; the write does"
    );
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("f.txt")).unwrap(),
        "changed\n"
    );
    let report = a.checkpoints().unwrap().rollback(1).unwrap();
    assert_eq!(report.restored.len(), 1);
    assert_eq!(
        std::fs::read(e.project.path().join("f.txt")).unwrap(),
        original
    );
}
