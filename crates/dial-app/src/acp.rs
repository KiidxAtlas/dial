//! Agent Client Protocol v1 over stdio JSON-RPC 2.0.
//! Uses the RPC actor in-process. When the client advertises `fs.writeTextFile` (and optionally
//! `fs.readTextFile`), plain text edits inside the project go through `fs/write_text_file` and reads
//! through `fs/read_text_file`, so the editor's buffers are used (see `rpc::client_fs`). Terminal,
//! authentication and MCP bridges are not installed.
use crate::{config::paths::Layout, config::types::Config};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use crate::platform;

pub fn run(layout: Layout, config: Config) -> Result<()> {
    run_with_launch(layout, config, crate::agent::modes::Launch::default())
}
/// Run with the same process-scoped CLI restrictions as the RPC actor.
pub fn run_with_launch(
    layout: Layout,
    config: Config,
    launch: crate::agent::modes::Launch,
) -> Result<()> {
    crate::rpc::run_acp(layout, config, launch)
}

struct Pending {
    method: String,
    session: Option<String>,
}
/// One live call owns its wire identity and output. Names alone cannot correlate overlapping calls.
struct ActiveTool {
    id: String,
    name: String,
    call_id: Option<String>,
    output: String,
    pending: bool,
    /// Approval that created this placeholder; cleared when a call card adopts it, removed when decided.
    approval: Option<String>,
    /// Latest live status snapshot; replaced by each tool_progress event for this call.
    progress: String,
}

/// The active tool row a streamed event belongs to. An absent or empty call id is the legacy form
/// and routes by name, so it never matches a row by an empty id.
fn tool_position(tools: &[ActiveTool], event: &Value, name: &str) -> Option<usize> {
    match event["call_id"].as_str().filter(|id| !id.is_empty()) {
        Some(id) => tools
            .iter()
            .rposition(|tool| tool.call_id.as_deref() == Some(id)),
        None => tools.iter().rposition(|tool| tool.name == name),
    }
}

/// What the ACP card shows: streamed output, then the latest progress snapshot, if any.
fn live_text(tool: &ActiveTool) -> String {
    let mut text = tool.output.clone();
    if !tool.progress.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&tool.progress);
    }
    text
}
pub(crate) struct Adapter {
    layout: Layout,
    initialized: bool,
    image_input: bool,
    pending: HashMap<String, Pending>,
    sessions: HashSet<String>,
    active: Option<String>,
    permissions: HashMap<String, String>,
    tools: Vec<ActiveTool>,
    next_tool: u64,
    modes: HashMap<String, bool>,
    /// Per-session model options from the actor (`_acp_models`): current model, model list and
    /// thought levels. Prompt results refresh the current choice and keep the list.
    models: HashMap<String, Value>,
    /// Client `fs` capabilities from `initialize`: (readTextFile, writeTextFile).
    client_fs: (bool, bool),
    /// Agent-to-client fs requests awaiting the client's answer: wire id key -> (call id, is read).
    fs_requests: HashMap<String, (String, bool)>,
}

fn key(id: &Value) -> String {
    id.to_string()
}
fn response(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn error(id: &Value, code: i32, message: impl std::fmt::Display) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message.to_string()}})
}
/// ACP session methods `Adapter::prepare` translates; anything else is "method not found".
const SESSION_METHODS: &[&str] = &[
    "session/new",
    "session/load",
    "session/resume",
    "session/fork",
    "session/list",
    "session/prompt",
    "session/cancel",
    "session/close",
    "session/set_mode",
    "session/set_config_option",
];
fn unsupported_method(id: &Value, method: &str) -> Value {
    error(
        id,
        -32601,
        format!(
            "unsupported ACP method {method}; client terminal/auth/MCP bridges are not implemented"
        ),
    )
}
fn text_content(text: &Value) -> Value {
    json!({"type":"text","text":text})
}
/// Standard ACP `_meta` for text chunks from notice, background and fatal events. The chunk text is
/// unchanged; `dial` carries Dial's source fields and includes each optional one only when present.
fn source_meta(event: &Value) -> Value {
    let mut dial = json!({"event":event["event"]});
    for field in ["kind", "lane", "tokens", "name", "replace"] {
        if !event[field].is_null() {
            dial[field] = event[field].clone();
        }
    }
    json!({"dial":dial})
}
/// ACP stop reason for a finished prompt. Interruption stays `cancelled` and an exhausted step budget
/// is `max_turn_requests`. Other outcomes keep `end_turn`, with the authoritative Dial outcome and
/// report in `_meta.dial`, so failed, blocked and incomplete turns remain distinguishable.
fn prompt_stop(value: &Value) -> Value {
    if value["interrupted"] == true {
        return json!({"stopReason":"cancelled"});
    }
    let outcome = value["outcome"].as_str().unwrap_or_default();
    let stop = if value["step_limit"] == true {
        "max_turn_requests"
    } else {
        "end_turn"
    };
    if outcome == "completed" && stop == "end_turn" {
        return json!({"stopReason":stop});
    }
    let mut dial = json!({"outcome":outcome});
    if let Some(report) = value["text"].as_str() {
        dial["report"] = json!(report);
    }
    json!({"stopReason":stop,"_meta":{"dial":dial}})
}
/// ACP plan entry for one todo task. The `Status` match is exhaustive, so a new status cannot
/// silently render as pending. ACP has no blocked or abandoned status, so those tasks carry a
/// visible `[blocked]`/`[abandoned]` label (and the note) in their text, plus `_meta.dial`.
fn plan_entry(task: &Value) -> Value {
    use crate::agent::workflow::todo::Status;
    let raw = match task["status"].as_str() {
        Some("done") => "completed",
        Some("running") => "in_progress",
        Some(status) => status,
        None => "",
    };
    let status = serde_json::from_value::<Status>(json!(raw)).ok();
    let (acp, dial_status) = match status {
        Some(Status::Pending) => ("pending", None),
        Some(Status::InProgress) => ("in_progress", None),
        Some(Status::Completed) => ("completed", None),
        // Abandoned work closes out the plan but is not completed work.
        Some(Status::Abandoned) => ("completed", Some("abandoned")),
        // Blocked work is still outstanding; its blocker is the note.
        Some(Status::Blocked) => ("pending", Some("blocked")),
        None => ("pending", Some(raw)),
    };
    let mut entry = json!({"content":task["content"],"priority":"medium","status":acp});
    if let Some(dial_status) = dial_status {
        let content = task["content"].as_str().unwrap_or_default();
        let mut label = format!("[{dial_status}] {content}");
        let mut dial = json!({"status":dial_status});
        if let Some(note) = task["note"].as_str().filter(|note| !note.is_empty()) {
            label.push_str(&format!(" ({note})"));
            dial["note"] = json!(note);
        }
        entry["content"] = json!(label);
        entry["_meta"] = json!({"dial":dial});
    }
    entry
}
fn tool_kind(name: &str) -> &'static str {
    use crate::tools::surface::families::{is_file_edit, is_file_search};
    match name {
        "read" => "read",
        "revert_edit" => "edit",
        "bash" | "eval" => "execute",
        "ast_search" => "search",
        "web_search" | "web_fetch" => "fetch",
        "todo" => "think",
        "exit_plan" => "switch_mode",
        name if is_file_edit(name) => "edit",
        name if is_file_search(name) => "search",
        _ => "other",
    }
}
fn mode_state(plan: bool) -> Value {
    json!({"currentModeId":if plan {"plan"} else {"default"},"availableModes":[
        {"id":"default","name":"Agent","description":"Operator-configured approval and sandbox policy"},
        {"id":"plan","name":"Plan","description":"Read-only exploration; implementation still requires operator permission"}
    ]})
}
/// Session config options: the plan/agent mode, and when the actor supplied them, the model and
/// thought-level selectors. The thought level is offered when `set_thinking` can set one; its
/// first choice, "default", drops the session's level so the model's own default applies again.
fn config_options(plan: bool, models: Option<&Value>) -> Value {
    let mut options = vec![
        json!({"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":if plan {"plan"} else {"default"},
        "options":[{"value":"default","name":"Agent"},{"value":"plan","name":"Plan"}]}),
    ];
    if let Some(models) = models {
        if let Some(list) = models["models"].as_array().filter(|list| !list.is_empty()) {
            options.push(
                json!({"id":"model","name":"Model","category":"model","type":"select",
                "currentValue":models["model"],"options":list}),
            );
        }
        let levels: Vec<&str> = models["levels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if models["settable"] == true && !levels.is_empty() {
            let default_name = match models["default_level"].as_str() {
                Some(level) => format!("Model default ({level})"),
                None => "Model default".to_owned(),
            };
            let mut choices: Vec<Value> = vec![json!({"value":"default","name":default_name})];
            choices.extend(
                levels
                    .iter()
                    .map(|level| json!({"value":level,"name":level})),
            );
            let current = models["thought_level"].as_str().unwrap_or("default");
            options.push(
                json!({"id":"thought_level","name":"Thinking","category":"thought_level",
                "type":"select","currentValue":current,"options":choices}),
            );
        }
    }
    Value::Array(options)
}

impl Adapter {
    pub(crate) fn new(layout: Layout) -> Self {
        Self {
            layout,
            initialized: false,
            image_input: false,
            pending: HashMap::new(),
            sessions: HashSet::new(),
            active: None,
            permissions: HashMap::new(),
            tools: Vec::new(),
            next_tool: 0,
            modes: HashMap::new(),
            models: HashMap::new(),
            client_fs: (false, false),
            fs_requests: HashMap::new(),
        }
    }
    /// Client fs capabilities negotiated at `initialize`: (read, write).
    pub(crate) fn client_fs(&self) -> (bool, bool) {
        self.client_fs
    }
    /// Return an actor request and immediate wire responses. Client responses answer permission
    /// requests or the agent's `fs/*` requests.
    pub(crate) fn receive(&mut self, wire: Value) -> (Option<Value>, Vec<Value>) {
        let id = wire.get("id").cloned().unwrap_or(Value::Null);
        if !wire.is_object()
            || wire["jsonrpc"] != "2.0"
            || (!id.is_null() && !id.is_string() && !id.is_number())
        {
            return (
                None,
                vec![error(&Value::Null, -32600, "invalid JSON-RPC 2.0 envelope")],
            );
        }
        if wire.get("method").is_none() {
            if let Some((call, read)) = self.fs_requests.remove(&key(&id)) {
                let (output, is_error) = match (wire.get("error"), &wire["result"]["content"]) {
                    (Some(e), _) => (
                        e["message"]
                            .as_str()
                            .unwrap_or("client filesystem error")
                            .to_owned(),
                        true,
                    ),
                    (None, Value::String(text)) if read => (text.clone(), false),
                    (None, _) if read => (
                        "the client's fs/read_text_file result has no text content".into(),
                        true,
                    ),
                    (None, _) => (String::new(), false),
                };
                return (
                    Some(json!({"id":null,"method":"_fs_result",
                        "params":{"call_id":call,"output":output,"is_error":is_error}})),
                    Vec::new(),
                );
            }
            let Some(approval) = self.permissions.remove(&key(&id)) else {
                return (None, Vec::new());
            };
            let outcome = &wire["result"]["outcome"];
            let decision = if wire.get("error").is_none() && outcome["outcome"] == "selected" {
                match outcome["optionId"].as_str() {
                    Some("allow") => "allow",
                    Some("always") => "always",
                    Some("project") => "project",
                    _ => "deny",
                }
            } else {
                "deny"
            };
            return (
                Some(
                    json!({"id":null,"method":"approve","params":{"approval_id":approval,"decision":decision}}),
                ),
                Vec::new(),
            );
        }
        let Some(method) = wire["method"].as_str() else {
            return (None, vec![error(&id, -32600, "method must be a string")]);
        };
        let notification = wire.get("id").is_none();
        if method == "$/cancel_request" {
            return (None, Vec::new());
        }
        if notification && method != "session/cancel" {
            return (None, Vec::new());
        }
        if !notification && id.is_null() {
            return (
                None,
                vec![error(&id, -32600, "request id must be a string or number")],
            );
        }
        // Check correlation before preparation: prompt preparation can persist attachments, and
        // cancellation must not consume an existing prompt's response slot.
        if !notification && self.pending.contains_key(&key(&id)) {
            return (
                None,
                vec![error(&id, -32602, "request id is already in flight")],
            );
        }
        let result = self.prepare(method, &wire["params"], &id);
        match result {
            Ok((request, replies)) => (request, replies),
            Err(e) => (
                None,
                if notification {
                    Vec::new()
                } else {
                    vec![error(&id, -32602, format!("{e:#}"))]
                },
            ),
        }
    }
    fn prepare(
        &mut self,
        method: &str,
        params: &Value,
        id: &Value,
    ) -> Result<(Option<Value>, Vec<Value>)> {
        if method == "initialize" {
            ensure!(!self.initialized, "already initialized");
            ensure!(
                params["protocolVersion"].as_u64().is_some(),
                "protocolVersion must be an integer"
            );
            // The capabilities are client offers, not requests. Only the fs bridge is used.
            let fs = &params["clientCapabilities"]["fs"];
            self.client_fs = (fs["readTextFile"] == true, fs["writeTextFile"] == true);
            let bridges: Vec<&str> = match self.client_fs {
                (true, true) => vec!["fs/read_text_file", "fs/write_text_file"],
                (_, true) => vec!["fs/write_text_file"],
                _ => Vec::new(),
            };
            self.initialized = true;
            return Ok((
                None,
                vec![response(
                    id,
                    json!({"protocolVersion":1,
                        "agentInfo":{"name":"dial","title":"Dial","version":crate::build_info::VERSION},
                        "authMethods":[{"id":"local","name":"Existing Dial provider configuration","description":"Configure credentials outside ACP; no terminal or OAuth authentication bridge"}],
                        "agentCapabilities":{"loadSession":true,"promptCapabilities":{"embeddedContext":true,"image":self.image_input,"audio":false},
                            "mcpCapabilities":{"http":false,"sse":false},"sessionCapabilities":{"list":{},"fork":{},"resume":{},"close":{}}},
                        "_meta":{"dial":{"cwd":self.layout.project_root,"clientBridges":bridges,"permissionRequests":"required for operator ask policy; failure denies","questionInput":{"supported":false,"reason":"No custom human-input capability is negotiated; permission responses are not question answers"},"cwdPolicy":"one launched project; start dial -C <cwd> acp for another project"}}
                    }),
                )],
            ));
        }
        ensure!(self.initialized, "initialize must precede session methods");
        if method == "authenticate" {
            ensure!(
                params["methodId"] == "local",
                "unsupported authentication method; only existing local configuration is supported"
            );
            return Ok((None, vec![response(id, json!({}))]));
        }
        // An unknown method is "method not found", whatever its params look like.
        if !SESSION_METHODS.contains(&method) {
            return Ok((None, vec![unsupported_method(id, method)]));
        }
        ensure!(params.is_object(), "params must be an object");
        let mut actor_params = json!({"_acp":true});
        let session = params["sessionId"].as_str().map(str::to_owned);
        let actor_method = match method {
            "session/new" | "session/load" | "session/resume" | "session/fork" => {
                self.cwd(params["cwd"].as_str().context("cwd is required")?)?;
                let servers = params["mcpServers"]
                    .as_array()
                    .context("mcpServers must be an array")?;
                ensure!(
                    servers.is_empty(),
                    "client MCP servers are unsupported; configure operator-owned Dial adapters instead"
                );
                if let Some(dirs) = params.get("additionalDirectories") {
                    ensure!(
                        dirs.as_array().is_some_and(|d| d.is_empty()),
                        "additionalDirectories client bridge is unsupported"
                    );
                }
                actor_params["_replay"] = json!(method == "session/load");
                match method {
                    "session/new" => "new_session",
                    "session/fork" => "fork_session",
                    _ => "resume",
                }
            }
            "session/list" => {
                if let Some(cwd) = params["cwd"].as_str() {
                    self.cwd(cwd)?;
                }
                ensure!(
                    params["cwd"].is_null() || params["cwd"].is_string(),
                    "cwd must be a string"
                );
                ensure!(
                    params["cursor"].is_null() || params["cursor"].is_string(),
                    "cursor must be a string"
                );
                if let Some(dirs) = params.get("additionalDirectories") {
                    ensure!(
                        dirs.as_array().is_some_and(|d| d.is_empty()),
                        "additionalDirectories client bridge is unsupported"
                    );
                }
                actor_params["cursor"] = params["cursor"].clone();
                "list_sessions"
            }
            "session/prompt" => {
                ensure!(
                    session
                        .as_deref()
                        .is_some_and(|s| self.sessions.contains(s)),
                    "session is not open"
                );
                let blocks = params["prompt"]
                    .as_array()
                    .context("prompt must be a content-block array")?;
                let (text, message) = self.prompt(blocks)?;
                actor_params["text"] = json!(text);
                actor_params["_message"] = message;
                if let Some(ctx) = params
                    .get("_meta")
                    .and_then(|meta| meta.get("client_context"))
                    .or_else(|| params.get("client_context"))
                    .filter(|value| !value.is_null())
                {
                    actor_params["client_context"] = ctx.clone();
                }
                "send"
            }
            "session/cancel" => {
                let session = session.as_deref().context("sessionId is required")?;
                ensure!(self.sessions.contains(session), "session is not open");
                // The core has only one running turn. Never cancel another session's turn.
                if self.active.as_deref() != Some(session) {
                    return Ok((
                        None,
                        if id.is_null() {
                            Vec::new()
                        } else {
                            vec![response(id, json!({}))]
                        },
                    ));
                }
                self.permissions.clear();
                // A cancelled write may already have applied. Keep its correlation for
                // the late acknowledgement required by ClientFsCalls reconciliation.
                self.fs_requests.retain(|_, (_, read)| !*read);
                "abort"
            }
            "session/close" => {
                actor_params["_active"] = json!(session.as_deref() == self.active.as_deref());
                "close_session"
            }
            "session/set_mode" => {
                let mode = &params["modeId"];
                ensure!(
                    mode == "plan" || mode == "default",
                    "mode must be plan or default"
                );
                actor_params["enabled"] = json!(mode == "plan");
                "plan"
            }
            "session/set_config_option" => {
                let value = &params["value"];
                match params["configId"].as_str() {
                    Some("mode") => {
                        ensure!(
                            value == "plan" || value == "default",
                            "mode must be plan or default"
                        );
                        actor_params["enabled"] = json!(value == "plan");
                        "plan"
                    }
                    Some("model") => {
                        let (provider, model) = value
                            .as_str()
                            .and_then(|value| value.split_once('/'))
                            .filter(|(provider, model)| !provider.is_empty() && !model.is_empty())
                            .context("model value must be provider/model")?;
                        actor_params["provider"] = json!(provider);
                        actor_params["model_id"] = json!(model);
                        "set_model"
                    }
                    Some("thought_level") => {
                        let level = value
                            .as_str()
                            .context("thought_level value must be a string")?;
                        actor_params["level"] = json!(level);
                        "set_thinking"
                    }
                    _ => {
                        anyhow::bail!("supported config options are mode, model and thought_level")
                    }
                }
            }
            _ => return Ok((None, vec![unsupported_method(id, method)])),
        };
        if actor_method != "new_session" && actor_method != "list_sessions" {
            let session = session.as_deref().context("sessionId is required")?;
            if !matches!(actor_method, "resume" | "fork_session") {
                ensure!(self.sessions.contains(session), "session is not open");
            }
            actor_params["session_id"] = json!(session);
        }
        if !id.is_null() {
            self.pending.insert(
                key(id),
                Pending {
                    method: method.into(),
                    session,
                },
            );
        }
        Ok((
            Some(json!({"id":id,"method":actor_method,"params":actor_params})),
            Vec::new(),
        ))
    }
    fn cwd(&self, cwd: &str) -> Result<()> {
        ensure!(Path::new(cwd).is_absolute(), "cwd must be absolute");
        ensure!(
            fs::canonicalize(cwd)? == self.layout.project_root,
            "cwd differs from launched project; launch dial -C <cwd> acp"
        );
        self.layout.ensure_project_outside_storage()
    }
    fn prompt(&self, blocks: &[Value]) -> Result<(String, Value)> {
        ensure!(blocks.len() <= 64, "at most 64 prompt content blocks");
        let mut text = String::new();
        let mut images = Vec::new();
        for block in blocks {
            let part = match block["type"].as_str() {
                Some("text") => block["text"]
                    .as_str()
                    .context("text block requires text")?
                    .to_owned(),
                Some("image") => {
                    images.push(self.image(&block["data"], &block["mimeType"])?);
                    "[Image attached]".to_owned()
                }
                Some("resource") => {
                    let resource = &block["resource"];
                    let uri = resource["uri"]
                        .as_str()
                        .context("embedded resource requires uri")?;
                    if let Some(body) = resource["text"].as_str() {
                        format!("Referenced resource {uri}:\n{body}")
                    } else if resource["mimeType"]
                        .as_str()
                        .is_some_and(|m| m.starts_with("image/"))
                    {
                        images.push(self.image(&resource["blob"], &resource["mimeType"])?);
                        format!("[Image resource attached: {uri}]")
                    } else {
                        let bytes = STANDARD.decode(
                            resource["blob"]
                                .as_str()
                                .context("resource requires text or base64 blob")?,
                        )?;
                        format!(
                            "Referenced resource {uri}:\n{}",
                            String::from_utf8(bytes)
                                .context("non-image resource blob must be UTF-8")?
                        )
                    }
                }
                Some("resource_link") => {
                    let uri = block["uri"]
                        .as_str()
                        .context("resource_link requires uri")?;
                    let path = self.file_uri(uri)?;
                    let file = self.resource_file(&path)?;
                    ensure!(
                        file.metadata()?.is_file(),
                        "resource must be a regular project file"
                    );
                    if crate::llm::images::is_image(&path) {
                        let mut bytes = Vec::new();
                        file.take(crate::llm::images::MAX_IMAGE_BYTES + 1)
                            .read_to_end(&mut bytes)?;
                        images.push(self.image_bytes(bytes, None)?);
                        format!("[Image resource attached: {uri}]")
                    } else {
                        let mut bytes = Vec::new();
                        file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
                        ensure!(
                            bytes.len() <= 1024 * 1024,
                            "resource exceeds 1 MiB; embed a selected excerpt instead"
                        );
                        format!(
                            "Referenced resource {uri}:\n{}",
                            String::from_utf8(bytes).context(
                                "resource is not UTF-8; embed a supported image instead"
                            )?
                        )
                    }
                }
                _ => anyhow::bail!(
                    "unsupported content block (audio and remote/client resource bridges are not supported)"
                ),
            };
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&part);
            ensure!(text.len() <= 262_144, "expanded prompt exceeds 256 KiB");
        }
        ensure!(!text.trim().is_empty(), "prompt is empty");
        // `/custom args` and `/skill:name task` expand as they do in the terminal.
        if let Some(expanded) = crate::app::expand_prompt_command(&self.layout, &text)? {
            text = expanded;
        }
        let mut message = json!({"role":"user","content":text});
        if !images.is_empty() {
            message["dial_images"] = json!(images);
        }
        Ok((text, message))
    }
    fn file_uri(&self, uri: &str) -> Result<PathBuf> {
        let url = url::Url::parse(uri)?;
        ensure!(
            url.scheme() == "file" && url.query().is_none() && url.fragment().is_none(),
            "resource links must be local file:// URLs; client/remote resource fetching is unsupported"
        );
        let path = url
            .to_file_path()
            .map_err(|_| anyhow::anyhow!("invalid local file URI"))?
            .canonicalize()?;
        ensure!(
            path.starts_with(&self.layout.project_root),
            "resource resolves outside project; embed its content explicitly instead"
        );
        Ok(path)
    }
    /// Open by walking held directory handles without following replacement reparse points.
    /// A running project tool must not race a resource read into operator-private files.
    fn resource_file(&self, path: &Path) -> Result<fs::File> {
        let relative = path.strip_prefix(&self.layout.project_root)?;
        Ok(platform::fs::open_beneath(
            &self.layout.project_root,
            relative,
            false,
        )?)
    }

    fn image(&self, data: &Value, mime: &Value) -> Result<Value> {
        let mime = mime.as_str().context("image requires mimeType")?;
        let data = data.as_str().context("image requires base64 data")?;
        ensure!(data.len() <= 7 * 1024 * 1024, "encoded image exceeds limit");
        self.image_bytes(STANDARD.decode(data)?, Some(mime))
    }
    fn image_bytes(&self, bytes: Vec<u8>, requested_mime: Option<&str>) -> Result<Value> {
        ensure!(
            self.image_input,
            "the configured model does not support image input"
        );
        ensure!(
            bytes.len() as u64 <= crate::llm::images::MAX_IMAGE_BYTES,
            "image exceeds 5 MiB"
        );
        let (mime, ext) = match image::guess_format(&bytes)? {
            image::ImageFormat::Png => ("image/png", "png"),
            image::ImageFormat::Jpeg => ("image/jpeg", "jpg"),
            image::ImageFormat::Gif => ("image/gif", "gif"),
            image::ImageFormat::WebP => ("image/webp", "webp"),
            _ => anyhow::bail!("unsupported image format"),
        };
        ensure!(
            requested_mime.is_none_or(|requested| requested == mime),
            "image bytes do not match mimeType"
        );
        let hash = dial_core::sha256_hex(&bytes);
        let dir = self.layout.state_dir.join("acp-images");
        platform::fs::create_dir_owner_only(fs::DirBuilder::new().recursive(true), &dir)?;
        ensure!(
            dir.canonicalize()?
                .starts_with(self.layout.state_dir.canonicalize()?),
            "image storage escapes private state"
        );
        let path = dir.join(format!("{hash}.{ext}"));
        // Atomic and always rewritten: a torn file from an earlier crash must never be reused.
        crate::config::settings_store::write_private(&path, &bytes)?;
        let reference = crate::llm::images::user_attachment(&self.layout.project_root, &path)?;
        ensure!(
            reference["sha256"].as_str() == Some(hash.as_str()),
            "stored attachment content differs"
        );
        Ok(reference)
    }
    /// Records the actor's model options for `session`. An answer without a model list keeps the
    /// stored list and updates the current choice. Returns whether the stored options changed.
    fn store_models(&mut self, session: &str, options: &Value) -> bool {
        let Some(fields) = options.as_object() else {
            return false;
        };
        let stored = self
            .models
            .entry(session.to_owned())
            .or_insert_with(|| json!({}));
        let before = stored.clone();
        for (name, value) in fields {
            stored[name] = value.clone();
        }
        *stored != before
    }
    fn update(&self, update: Value) -> Option<Value> {
        self.active.as_ref().map(|session|json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}}))
    }
    fn replay(&self, message: &Value) -> Vec<Value> {
        use dial_protocol::transcript::{ReplayItem, classify_session_message};
        let item = classify_session_message(message);
        let mut updates = Vec::new();
        let chunk = match &item {
            ReplayItem::Harness { .. } => return updates,
            ReplayItem::User { text, .. } => Some(("user_message_chunk", text)),
            ReplayItem::Assistant { text, reasoning } => {
                if !reasoning.is_empty()
                    && let Some(update) = self.update(json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":reasoning}}))
                {
                    updates.push(update);
                }
                Some(("agent_message_chunk", text))
            }
            _ => None,
        };
        if let Some((kind, text)) = chunk {
            if !text.is_empty()
                && let Some(update) =
                    self.update(json!({"sessionUpdate":kind,"content":{"type":"text","text":text}}))
            {
                updates.push(update);
            }
            for reference in message["dial_images"].as_array().into_iter().flatten() {
                let content = match crate::llm::images::verified_bytes(reference) {
                    Ok((bytes, mime)) => {
                        json!({"type":"image","mimeType":mime,"data":STANDARD.encode(bytes)})
                    }
                    Err(e) => {
                        json!({"type":"text","text":format!("[Stored image unavailable: {e:#}]")})
                    }
                };
                if let Some(update) = self.update(json!({"sessionUpdate":kind,"content":content})) {
                    updates.push(update);
                }
            }
        }
        for call in message["tool_calls"].as_array().into_iter().flatten() {
            let name = call["function"]["name"].as_str().unwrap_or("tool");
            let args = call["function"]["arguments"]
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .unwrap_or_else(|| call["function"]["arguments"].clone());
            if let Some(update)=self.update(json!({"sessionUpdate":"tool_call","toolCallId":call["id"],"title":name,"kind":tool_kind(name),"status":"in_progress","rawInput":args})){updates.push(update);}
        }
        if let ReplayItem::Tool { text, outcome } = item {
            let mut content = vec![json!({"type":"content","content":{"type":"text","text":text}})];
            for reference in message["dial_images"].as_array().into_iter().flatten() {
                let image = match crate::llm::images::verified_bytes(reference) {
                    Ok((bytes, mime)) => {
                        json!({"type":"image","mimeType":mime,"data":STANDARD.encode(bytes)})
                    }
                    Err(e) => {
                        json!({"type":"text","text":format!("[Stored image unavailable: {e:#}]")})
                    }
                };
                content.push(json!({"type":"content","content":image}));
            }
            if let Some(update) = self.update(
                json!({"sessionUpdate":"tool_call_update","toolCallId":message["tool_call_id"],
                "status":if outcome.is_error == Some(true) {"failed"} else {"completed"},
                "content":content}),
            ) {
                updates.push(update);
            }
        }
        updates
    }

    pub(crate) fn emit(&mut self, event: Value) -> Vec<Value> {
        if let Some(id) = event
            .get("id")
            .filter(|_| event.get("result").is_some() || event.get("error").is_some())
        {
            let Some(pending) = self.pending.remove(&key(id)) else {
                return Vec::new();
            };
            if let Some(e) = event.get("error") {
                return vec![error(
                    id,
                    -32603,
                    e["message"].as_str().unwrap_or("actor error"),
                )];
            }
            let value = &event["result"];
            let mut updates = Vec::new();
            let result = match pending.method.as_str() {
                "session/new" | "session/load" | "session/resume" | "session/fork" => {
                    let session = value["session_id"].as_str().unwrap_or("").to_owned();
                    self.sessions.insert(session.clone());
                    self.active = Some(session.clone());
                    self.tools.clear();
                    let plan = value["plan_mode"].as_bool().unwrap_or(false);
                    self.modes.insert(session.clone(), plan);
                    self.store_models(&session, &value["_acp_models"]);
                    let mut result = json!({"modes":mode_state(plan),
                        "configOptions":config_options(plan, self.models.get(&session))});
                    if matches!(pending.method.as_str(), "session/new" | "session/fork") {
                        result["sessionId"] = json!(session);
                    }
                    result
                }
                "session/list" => value.clone(),
                "session/prompt" => {
                    self.permissions.clear();
                    self.fs_requests.retain(|_, (_, read)| !*read);
                    let plan = value["plan_mode"].as_bool().unwrap_or(false);
                    if let Some(session) = self.active.clone() {
                        let mode_changed = self.modes.insert(session.clone(), plan) != Some(plan);
                        let models_changed = self.store_models(&session, &value["_acp_models"]);
                        if mode_changed
                            && let Some(update) = self.update(json!({"sessionUpdate":"current_mode_update","currentModeId":if plan {"plan"} else {"default"}}))
                        {
                            updates.push(update);
                        }
                        if mode_changed || models_changed {
                            let options = config_options(plan, self.models.get(&session));
                            if let Some(update)=self.update(json!({"sessionUpdate":"config_option_update","configOptions":options})){updates.push(update);}
                        }
                    }
                    // ACP stop reasons cannot say failed, blocked or needs input; say it in the
                    // transcript so editors that ignore `_meta` still show the turn did not finish.
                    let outcome = value["outcome"].as_str().unwrap_or_default();
                    if value["interrupted"] != true && !outcome.is_empty() && outcome != "completed"
                    {
                        let notice =
                            format!("\n\nDial: the turn ended as {}.", outcome.replace('_', " "));
                        if let Some(update) =
                            self.update(json!({"sessionUpdate":"agent_message_chunk",
                            "content":text_content(&json!(notice)),
                            "_meta":{"dial":{"event":"outcome","outcome":outcome}}}))
                        {
                            updates.push(update);
                        }
                    }
                    prompt_stop(value)
                }
                "session/close" => {
                    if let Some(session) = pending.session {
                        self.sessions.remove(&session);
                        self.modes.remove(&session);
                        self.models.remove(&session);
                        if self.active.as_ref() == Some(&session) {
                            self.active = None;
                            self.tools.clear();
                            self.permissions.clear();
                        }
                    }
                    json!({})
                }
                "session/set_mode" | "session/set_config_option" => {
                    // `plan` answers carry `enabled`; model and thinking answers keep the mode.
                    let previous = pending
                        .session
                        .as_ref()
                        .and_then(|session| self.modes.get(session).copied())
                        .unwrap_or(false);
                    let plan = value["enabled"].as_bool().unwrap_or(previous);
                    if let Some(session) = &pending.session {
                        self.modes.insert(session.clone(), plan);
                        self.store_models(session, &value["_acp_models"]);
                        self.active = Some(session.clone());
                    }
                    let options = config_options(
                        plan,
                        pending
                            .session
                            .as_ref()
                            .and_then(|session| self.models.get(session)),
                    );
                    if value.get("enabled").is_some()
                        && let Some(update) = self.update(json!({"sessionUpdate":"current_mode_update","currentModeId":if plan {"plan"} else {"default"}}))
                    {
                        updates.push(update);
                    }
                    if let Some(update) = self.update(
                        json!({"sessionUpdate":"config_option_update","configOptions":options}),
                    ) {
                        updates.push(update);
                    }
                    if pending.method == "session/set_config_option" {
                        json!({"configOptions":options})
                    } else {
                        json!({})
                    }
                }
                _ => json!({}),
            };
            // Session history belongs before load's response; new sessions have no early updates.
            updates.push(response(id, result));
            return updates;
        }
        let update = match event["event"].as_str().unwrap_or("") {
            "ready" => {
                self.image_input = event["image_input"].as_bool().unwrap_or(false);
                return Vec::new();
            }
            "replay_message" => return self.replay(&event["message"]),
            "active_session" => {
                self.active = event["session_id"].as_str().map(str::to_owned);
                self.tools.clear();
                return Vec::new();
            }
            "text" => {
                json!({"sessionUpdate":"agent_message_chunk","content":text_content(&event["delta"])})
            }
            "reasoning" => {
                json!({"sessionUpdate":"agent_thought_chunk","content":text_content(&event["delta"])})
            }
            "client_fs_request" => {
                let (Some(session), Some(call)) = (&self.active, event["call_id"].as_str()) else {
                    return Vec::new();
                };
                let (method, params, read) = match event["operation"].as_str() {
                    Some("read") if self.client_fs.0 => (
                        "fs/read_text_file",
                        json!({"sessionId":session,"path":event["path"]}),
                        true,
                    ),
                    Some("write") if self.client_fs.1 => (
                        "fs/write_text_file",
                        json!({"sessionId":session,"path":event["path"],"content":event["content"]}),
                        false,
                    ),
                    _ => return Vec::new(),
                };
                let id = json!(format!("dial-fs-{call}"));
                self.fs_requests.insert(key(&id), (call.to_owned(), read));
                return vec![json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})];
            }
            "approval" => {
                let Some(session) = &self.active else {
                    return Vec::new();
                };
                let Some(approval) = event["approval_id"].as_str() else {
                    return Vec::new();
                };
                let id = format!("dial-permission-{approval}");
                self.permissions.insert(key(&json!(id)), approval.into());
                let name = event["tool"].as_str().unwrap_or("tool");
                let call_id = event["call_id"].as_str();
                // Attach to the call card with this call ID. Without one, add a placeholder that the
                // call's own tool_call adopts, or that `approval_resolved` removes once decided.
                let existing = call_id.and_then(|call| {
                    self.tools
                        .iter()
                        .rev()
                        .find(|tool| tool.call_id.as_deref() == Some(call))
                        .map(|tool| tool.id.clone())
                });
                let tool = match existing {
                    Some(tool) => tool,
                    None => {
                        self.tools.push(ActiveTool {
                            id: approval.into(),
                            name: name.into(),
                            call_id: call_id.map(str::to_owned),
                            output: String::new(),
                            pending: true,
                            approval: Some(approval.into()),
                            progress: String::new(),
                        });
                        approval.into()
                    }
                };
                return vec![
                    json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{"sessionId":session,
                    "toolCall":{"toolCallId":tool,"title":event["summary"],"kind":tool_kind(name),"status":"pending"},
                    "options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"},{"optionId":"always","name":"Allow always","kind":"allow_always"},{"optionId":"project","name":"Allow always in this project","kind":"allow_always"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]}}),
                ];
            }
            "approval_resolved" => {
                if let Some(approval) = event["approval_id"].as_str() {
                    // A decided request is no longer pending: drop its reply mapping and any placeholder.
                    self.permissions
                        .remove(&key(&json!(format!("dial-permission-{approval}"))));
                    self.tools
                        .retain(|tool| tool.approval.as_deref() != Some(approval));
                }
                return Vec::new();
            }
            "tool_call" => {
                let name = event["name"].as_str().unwrap_or("tool");
                let call_id = event["call_id"].as_str().map(str::to_owned);
                let id = if let Some(tool) = self.tools.iter_mut().rev().find(|tool| {
                    tool.pending
                        && tool.name == name
                        && match (&tool.call_id, &call_id) {
                            (Some(own), Some(new)) => own == new,
                            (Some(_), None) => false,
                            (None, _) => true,
                        }
                }) {
                    tool.pending = false;
                    tool.call_id = call_id;
                    tool.approval = None;
                    tool.id.clone()
                } else {
                    self.next_tool += 1;
                    let id = format!("dial-tool-{}", self.next_tool);
                    self.tools.push(ActiveTool {
                        id: id.clone(),
                        name: name.into(),
                        call_id,
                        output: String::new(),
                        pending: false,
                        approval: None,
                        progress: String::new(),
                    });
                    id
                };
                json!({"sessionUpdate":"tool_call","toolCallId":id,"title":event["summary"],"kind":tool_kind(name),"status":"in_progress","rawInput":{"tool":name,"summary":event["summary"]}})
            }
            "tool_result" | "tool_output" | "tool_progress" => {
                let name = event["name"].as_str().unwrap_or("tool");
                let Some(position) = tool_position(&self.tools, &event, name) else {
                    return Vec::new();
                };
                let id = self.tools[position].id.clone();
                let partial = event["event"] != "tool_result";
                let text = if event["event"] == "tool_output" {
                    let tool = &mut self.tools[position];
                    if let Some(delta) = event["delta"].as_str() {
                        tool.output.push_str(delta);
                    }
                    if tool.output.len() > 24 * 1024 {
                        tool.output =
                            crate::agent::safety::guard::clip_middle(&tool.output, 24 * 1024);
                    }
                    live_text(tool)
                } else if event["event"] == "tool_progress" {
                    // A snapshot replaces the previous one for this call; streamed output stays.
                    let tool = &mut self.tools[position];
                    tool.progress = event["text"].as_str().unwrap_or("").to_owned();
                    live_text(tool)
                } else {
                    event["text"].as_str().unwrap_or("").to_owned()
                };
                if !partial {
                    self.tools.remove(position);
                }
                json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":if partial {"in_progress"} else if event["is_error"]==true {"failed"} else {"completed"},"content":[{"type":"content","content":{"type":"text","text":text}}],"rawOutput":event.get("data")})
            }
            "todo" => {
                let entries: Vec<_> = event["tasks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(plan_entry)
                    .collect();
                json!({"sessionUpdate":"plan","entries":entries})
            }
            "notice" | "background" | "fatal" => {
                json!({"sessionUpdate":"agent_message_chunk","content":text_content(&event["message"]),"_meta":source_meta(&event)})
            }
            _ => return Vec::new(),
        };
        self.update(update).into_iter().collect()
    }
}

#[cfg(test)]
mod tests;
