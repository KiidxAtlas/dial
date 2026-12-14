//! A toolkit-neutral conversation view built from the engine's messages and events.
//!
//! [`Client`](crate::Client) deliberately renders nothing. [`Conversation`] is the shared step
//! every frontend would otherwise write itself: it folds persisted history (`messages`,
//! `replay_message`) and live events (`text`, `reasoning`, `tool_*`, `approval`, `question`,
//! `notice`, `todo`, …) into an ordered list of [`Entry`] values plus the pending approvals,
//! the open question and the todo list. A GUI draws `entries()` however it likes.
//!
//! The view is a projection, not a source of truth. When events are lost, replace both history
//! and live state with [`Conversation::load_snapshot`]. History alone cannot restore prompts.
//! A new connection starts a new sequence: call [`Conversation::new_connection`] with its
//! `ready` frame before feeding its messages.
use crate::{ApprovalRequest, Event, Message, Ready, RequestId};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

/// One row of the conversation, in display order.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    /// A user prompt.
    User(UserEntry),
    /// Assistant text, with any reasoning streamed before it.
    Assistant(AssistantEntry),
    /// One tool call and, once it settles, its result.
    Tool(Box<ToolEntry>),
    /// An engine notice (`notice`, or an interrupted turn).
    Notice(NoticeEntry),
    /// A failure: a refused or failed turn, a `fatal` event or a lost connection.
    Error(String),
}

/// A user prompt.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UserEntry {
    /// The prompt text.
    pub text: String,
    /// Number of attached images.
    pub images: usize,
    /// Display name of the Identity used for this turn, when known.
    pub identity_name: Option<String>,
}

/// Assistant output.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssistantEntry {
    /// Visible answer text.
    pub text: String,
    /// Reasoning text, when the model streams it.
    pub reasoning: String,
    /// Still receiving deltas.
    pub streaming: bool,
    /// A provider retry discarded this partial attempt. It stays in the view for display, but its
    /// text never stands in for the turn's answer.
    pub abandoned: bool,
    /// The engine queued this answer for automatic speech; playback may not have started yet.
    pub speech_queued: bool,
}

/// A tool call.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolEntry {
    /// Engine call id.
    pub call_id: String,
    /// Tool name.
    pub name: String,
    /// One-line summary from `tool_call`.
    pub summary: String,
    /// Arguments as streamed (`tool_arguments`) or recorded in history (JSON text).
    pub arguments: String,
    /// Live output streamed while the call runs (`tool_output`).
    pub output: String,
    /// Latest live status of the running call (`tool_progress`); each event replaces the last.
    /// Cleared when the call settles.
    pub progress: Option<String>,
    /// The engine-built card; render it instead of parsing `summary`.
    pub card: Option<ToolCard>,
    /// The settled result; `None` while the call runs.
    pub result: Option<ToolOutcome>,
    /// The model response that requested this call. Calls sharing a number were requested
    /// together in one response (a batch); the number only orders and groups them.
    pub batch: u32,
}

/// The card the terminal renders for a call (`tool_card`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolCard {
    /// Short action label.
    pub label: String,
    /// What the call acts on.
    pub target: String,
    /// Colour family (`tools`, `shell`, `edit`, `connect`, `workers`).
    pub tone: Option<String>,
    /// Body style (`text`, `quiet`, `diff`, `write`, `plan`, `workers`).
    pub body: Option<String>,
    /// Key facts as sent.
    pub facts: Vec<Value>,
    /// Compact preview text.
    pub preview: Option<String>,
}

/// A settled tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutcome {
    /// Result text (clipped in events; complete in history).
    pub text: String,
    /// Conservative failure flag: true for a known failure or an unknown outcome.
    /// Use [`ToolOutcome::succeeded`] to distinguish failure from missing metadata.
    pub is_error: bool,
    /// Whether the engine supplied an explicit `is_error` or a recognized settled `status`.
    /// False after a lost connection, for legacy content alone, or an unrecognized status alone.
    pub outcome_known: bool,
    /// `ok`, `error`, `blocked`, `skipped`, `timeout` or `aborted`, when the engine says.
    /// `None` does not establish success; consult `is_error` conservatively.
    pub status: Option<String>,
    /// Whether the call's side effects were `none`, `known` or `unknown`, when the engine says.
    /// A timeout or abort can leave them unknown.
    pub effects: Option<String>,
    /// Absolute paths the call changed.
    pub changed_paths: Vec<String>,
    /// Controller-observed process outcome, separate from tool-supplied result data.
    pub process: Option<Value>,
    /// Structured result data the engine attached, when present.
    pub data: Option<Value>,
}

impl Default for ToolOutcome {
    fn default() -> Self {
        Self {
            text: String::new(),
            is_error: true,
            outcome_known: false,
            status: None,
            effects: None,
            changed_paths: Vec::new(),
            process: None,
            data: None,
        }
    }
}

impl Event {
    /// Decode a live tool result with the same outcome rules as persisted conversation history.
    pub fn tool_outcome(&self) -> Option<ToolOutcome> {
        (self.kind == "tool_result").then(|| {
            tool_outcome(
                &self.body,
                self.body["text"].as_str().unwrap_or_default().to_owned(),
            )
        })
    }
}

impl ToolOutcome {
    /// Whether the call succeeded, or `None` when legacy history omitted its outcome.
    /// This avoids presenting the conservative `is_error` fallback as a known failure.
    pub fn succeeded(&self) -> Option<bool> {
        self.outcome_known.then_some(!self.is_error)
    }
}

/// An engine notice.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NoticeEntry {
    /// Readable text.
    pub message: String,
    /// Typed kind, when the engine sends one (`interrupted` for an interrupted turn).
    pub kind: Option<String>,
    /// `context`, `divider` or `alert`, when sent.
    pub lane: Option<String>,
    /// Whether this notice was queued for speech.
    pub speech_queued: bool,
}

/// A pending approval with the call it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    /// The request to answer with [`Client::approve`](crate::Client::approve).
    pub request: ApprovalRequest,
    /// The tool call waiting, when the engine names it.
    pub call_id: Option<String>,
}

/// Methods whose response ends a turn.
const TURN_METHODS: &[&str] = &["send", "retry", "live_listen"];

/// The conversation as a frontend shows it. Feed it every [`Message`] the client polls.
#[derive(Debug, Clone, Default)]
pub struct Conversation {
    session_id: Option<String>,
    entries: Vec<Entry>,
    approvals: Vec<PendingApproval>,
    question: Option<Value>,
    todo: Vec<Value>,
    turn_running: bool,
    turn_started_at_ms: Option<u64>,
    waiting_for_background: bool,
    /// The request whose response settles the running turn, when the frontend tracked one.
    turn_request: Option<RequestId>,
    turn_run_id: Option<String>,
    turn_outcome: Option<String>,
    guest_turn: bool,
    /// Whether assistant text streamed during the current turn. A response's text is shown
    /// only when nothing streamed, so an earlier attempt's partial text never hides it.
    turn_streamed: bool,
    needs_reload: bool,
    last_seq: Option<u64>,
    /// Row index per tool call id; the newest row for an id wins.
    tool_rows: HashMap<String, usize>,
    /// Rows of tool calls whose result has not settled yet, oldest first.
    running_tools: Vec<usize>,
    /// Assistant fragments and argument-only drafts produced since the last attempt boundary.
    attempt_rows: Vec<usize>,
    speculative_tools: Vec<usize>,
    /// The number given to tool rows from the current model response (see [`ToolEntry::batch`]).
    batch: u32,
    /// Whether a tool row already holds the current batch number.
    batch_used: bool,
    /// The response that produced the current batch has ended; the next tool row starts a new one.
    batch_closed: bool,
    /// Ids of runtime nodes seen in `state_node` events. A node whose parent is one of them runs
    /// inside another (a worker); any other parent is the journal entry it is anchored to.
    runtime_nodes: HashSet<String>,
}

impl Conversation {
    /// An empty view.
    pub fn new() -> Self {
        Self::default()
    }

    /// Rows in display order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Session the view shows, once known.
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Approvals waiting for an answer, oldest first.
    pub fn pending_approvals(&self) -> &[PendingApproval] {
        &self.approvals
    }

    /// The open question's `request` object, if one is waiting.
    pub fn question(&self) -> Option<&Value> {
        self.question.as_ref()
    }

    /// The latest todo list (`todo` event `tasks`).
    pub fn todo(&self) -> &[Value] {
        &self.todo
    }

    /// A local request or engine-admitted guest turn has not answered yet.
    pub fn turn_running(&self) -> bool {
        self.turn_running
    }

    /// Journal admission of the active or most recently settled turn on this connection.
    /// Ephemeral turns and older engines need not provide a receipt.
    pub fn turn_run_id(&self) -> Option<&str> {
        self.turn_run_id.as_deref()
    }

    /// Outcome of the current turn's reply, never inferred from an idle engine, rows or checks.
    /// `None` before a reply or after connection loss; `unknown` for a reply without an outcome.
    pub fn turn_outcome(&self) -> Option<&str> {
        self.turn_outcome.as_deref()
    }

    /// When this client observed the active turn start, in Unix milliseconds.
    pub fn turn_started_at_ms(&self) -> Option<u64> {
        self.turn_started_at_ms
    }

    /// Whether the controller is parked on owned work rather than calling the model.
    pub fn waiting_for_background(&self) -> bool {
        self.turn_running && self.waiting_for_background
    }

    fn set_turn_running(&mut self, running: bool) {
        self.turn_running = running;
        self.turn_request = None;
        self.turn_run_id = None;
        self.turn_outcome = None;
        self.guest_turn = false;
        self.end_batch();
        self.waiting_for_background = false;
        self.turn_started_at_ms = running.then(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64
        });
    }

    /// Events were lost: reload both history and live state with [`Conversation::load_snapshot`].
    pub fn needs_reload(&self) -> bool {
        self.needs_reload
    }

    /// Replace the rows with persisted history (the `messages` result, or `messages_page` pages
    /// concatenated in order). Does not clear [`Conversation::needs_reload`]: pending approvals,
    /// the open question and todo list require an authoritative live snapshot as well.
    pub fn load_history(&mut self, session_id: Option<&str>, messages: &[Value]) {
        if let Some(id) = session_id {
            if self.session_id.is_some() {
                self.switch_session(id);
            } else {
                self.session_id = Some(id.to_owned());
            }
        }
        self.clear_rows();
        for message in messages {
            self.push_message(message);
        }
    }

    /// Replace history and live state from one authoritative, same-connection snapshot.
    ///
    /// The snapshot must contain `session_id`, `seq` (the last event covered), `messages`,
    /// `busy`, `pending_approvals`, `question` (explicit null if absent), and `todo`. Empty lists
    /// must be explicit too. Older engines' `state` replies are not complete snapshots.
    ///
    /// Apply all messages preceding the snapshot response before calling this method: use
    /// `request`/`poll`, or drain `call`'s deferred messages first. History and live state must
    /// have been captured together, not assembled from independently racing queries.
    /// Returns false without changing the view for incomplete, stale or wrong-session data.
    pub fn load_snapshot(&mut self, snapshot: &Value) -> bool {
        let Some(session) = snapshot["session_id"].as_str().filter(|id| !id.is_empty()) else {
            return false;
        };
        let Some(seq) = snapshot["seq"].as_u64() else {
            return false;
        };
        let Some(messages) = snapshot["messages"].as_array() else {
            return false;
        };
        let Some(busy) = snapshot["busy"].as_bool() else {
            return false;
        };
        let Some(approvals) = snapshot["pending_approvals"].as_array() else {
            return false;
        };
        let Some(question) = snapshot.get("question") else {
            return false;
        };
        let Some(todo) = snapshot["todo"].as_array() else {
            return false;
        };
        if self.last_seq.is_some_and(|last| seq < last)
            // A recovery reply queued before a local send can have the same event watermark.
            // It cannot stand in for that request's response.
            || (!busy && self.turn_request.is_some())
            || self.session_id.as_deref().is_some_and(|id| id != session)
            || !(question.is_null()
                || question["question_id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty()))
        {
            return false;
        }
        let mut pending = Vec::new();
        for approval in approvals {
            if !approval["approval_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
                || !approval["tool"].is_string()
                || !approval["summary"].is_string()
            {
                return false;
            }
            let event = Event {
                kind: "approval".into(),
                body: approval.clone(),
            };
            pending.push(PendingApproval {
                request: event.approval().expect("approval event"),
                call_id: approval["call_id"].as_str().map(str::to_owned),
            });
        }
        self.load_history(Some(session), messages);
        self.approvals = pending;
        self.question = (!question.is_null()).then(|| question.clone());
        self.todo.clone_from(todo);
        // A different journal head invalidates our last reply. It may be historical,
        // however, so do not replay it as a fresh turn or completion.
        let replaced = !busy
            && snapshot["latest_run"]["run_id"]
                .as_str()
                .zip(self.turn_run_id())
                .is_some_and(|(latest, here)| latest != here);
        if replaced || busy != self.turn_running {
            self.set_turn_running(busy);
        } else if self.needs_reload {
            // A dropped event may have ended the wait. Recovery doesn't replay live transitions.
            self.waiting_for_background = false;
        }
        self.turn_streamed = false;
        self.last_seq = Some(seq);
        self.needs_reload = false;
        true
    }

    /// Start a new connection's event sequence, with its `ready` frame. Call it after the old
    /// connection's messages ([`Handoff::poll`](crate::Handoff::poll)) and before the new
    /// connection's.
    ///
    /// Ids from the old connection are void, so its pending approvals, open question and turn
    /// tracking are dropped, and a streaming answer is settled. A turn still running is marked
    /// with an error row, because its outcome is unknown. Rows already shown and tool results
    /// are kept. The `ready` frame's `seq` becomes the baseline, so the first event after it
    /// continues without a gap, and a gap the old connection left stays in
    /// [`Conversation::needs_reload`]. A reconnect to the same session keeps its rows, since
    /// nothing is replayed; a different session replaces them as `active_session` does.
    pub fn new_connection(&mut self, ready: &Ready) {
        self.last_seq = ready.raw["seq"].as_u64();
        self.void_connection_state();
        if ready.session_id.is_empty() {
            return;
        }
        // A view that never named a session keeps its rows: they came from this same session.
        if self.session_id.is_none() {
            self.session_id = Some(ready.session_id.clone());
        } else {
            self.switch_session(&ready.session_id);
        }
    }

    /// Drop what only the old connection could answer, and settle what it left running.
    fn void_connection_state(&mut self) {
        self.finish_streaming();
        let was_running = self.turn_running;
        self.set_turn_running(false);
        if was_running {
            self.entries.push(Entry::Error(
                "the turn was still running when its connection was replaced; its outcome is unknown"
                    .into(),
            ));
        }
        self.turn_streamed = false;
        self.approvals.clear();
        self.question = None;
        self.attempt_rows.clear();
        self.speculative_tools.clear();
        for index in std::mem::take(&mut self.running_tools) {
            self.settle_tool(
                index,
                ToolOutcome {
                    text: "Connection lost; the tool outcome is unknown".into(),
                    effects: Some("unknown".into()),
                    ..ToolOutcome::default()
                },
            );
        }
    }

    /// Show a prompt the frontend is about to `send`, and mark the turn running. The turn is not
    /// correlated with a request: any turn response (`send`, `retry`, `live_listen`) settles it.
    /// Prefer [`Conversation::push_turn`], which ignores replies to unrelated requests.
    pub fn push_user(&mut self, text: &str, images: usize) {
        self.finish_streaming();
        self.entries.push(Entry::User(UserEntry {
            text: text.to_owned(),
            images,
            identity_name: None,
        }));
        self.set_turn_running(true);
        self.turn_streamed = false;
        self.attempt_rows.clear();
    }

    /// Show a prompt sent with [`Client::send`](crate::Client::send) and track its request: only
    /// the response with that id settles the turn, so a refusal of an unrelated request cannot
    /// end it.
    pub fn push_turn(&mut self, text: &str, images: usize, request: RequestId) {
        self.push_user(text, images);
        self.turn_request = Some(request);
    }

    /// Attribute the prompt just queued by the frontend to the Identity sent with it.
    pub fn set_prompt_identity_name(&mut self, name: Option<&str>) {
        if let Some(Entry::User(prompt)) = self.entries.last_mut() {
            prompt.identity_name = name.map(str::to_owned);
        }
    }

    /// Track a turn started by a request other than `send` (for example `retry`), so that only its
    /// response settles the turn.
    pub fn expect_turn(&mut self, request: RequestId) {
        self.finish_streaming();
        self.set_turn_running(true);
        self.turn_request = Some(request);
        self.turn_streamed = false;
        self.attempt_rows.clear();
    }

    /// Fold one polled message in. Returns whether the view changed.
    pub fn apply(&mut self, message: &Message) -> bool {
        match message {
            Message::Event(event) => self.apply_event(event),
            Message::Response { id, method, result }
                if self.turn_running
                    && !self.guest_turn
                    && self.turn_request.map_or_else(
                        || TURN_METHODS.contains(&method.as_str()),
                        |expected| expected == *id,
                    )
                    && result
                        .as_ref()
                        .ok()
                        .is_none_or(|body| self.matches_turn(body)) =>
            {
                self.settle_turn(result.as_ref().map_err(ToString::to_string));
                true
            }
            Message::Response { .. } => false,
            Message::ProtocolError(error) => {
                self.entries.push(Entry::Error(error.to_string()));
                true
            }
            Message::Disconnected { .. } => {
                self.void_connection_state();
                self.entries
                    .push(Entry::Error("the engine connection ended".into()));
                true
            }
        }
    }

    /// Fold one event in. Unknown events are ignored. Returns whether the view changed.
    pub fn apply_event(&mut self, event: &Event) -> bool {
        if let Some(seq) = event.seq() {
            if self.last_seq.is_some_and(|last| seq <= last) {
                return false;
            }
            if self.last_seq.is_some_and(|last| seq != last + 1) {
                self.needs_reload = true;
            }
            self.last_seq = Some(seq);
        }
        let body = &event.body;
        let text = |key: &str| body[key].as_str().unwrap_or_default();
        if !matches!(event.kind.as_str(), "ready" | "active_session")
            && event
                .session_id()
                .zip(self.session_id())
                .is_some_and(|(id, here)| id != here)
        {
            return false;
        }
        match event.kind.as_str() {
            "ready" => {
                self.session_id = body["session_id"].as_str().map(str::to_owned);
                false
            }
            "run_started" => {
                let run = text("run_id");
                if run.is_empty() || !self.matches_turn(body) {
                    return false;
                }
                if let Some(request) = self.turn_request {
                    if event.request_id() != Some(request) {
                        return false;
                    }
                } else if !self.turn_running {
                    // Guest turns are admitted by the controller without a local request.
                    if !body["request_id"].is_null() || self.turn_run_id() == Some(run) {
                        return false;
                    }
                    self.set_turn_running(true);
                    self.guest_turn = true;
                }
                self.turn_run_id = Some(run.to_owned());
                true
            }
            // A successful top-level model request: `state_node` from a tree-event client,
            // `inference_done` once the client turned tree events off (`Launch::tree_events`).
            "state_node" => {
                let node = &body["node"];
                let top_level = node["parent"]
                    .as_str()
                    .is_none_or(|parent| !self.runtime_nodes.contains(parent));
                if let Some(id) = node["id"].as_str() {
                    self.runtime_nodes.insert(id.to_owned());
                }
                node["kind"] == "inference"
                    && top_level
                    && node["result"]["phase"] == "completed"
                    && self.end_model_request()
            }
            "state_reset" => {
                self.runtime_nodes.clear();
                false
            }
            "inference_done" => self.end_model_request(),
            "text" => {
                self.turn_streamed = true;
                self.assistant().text.push_str(text("delta"));
                true
            }
            "reasoning" => {
                self.assistant().reasoning.push_str(text("delta"));
                true
            }
            "tool_arguments" => {
                let new = !self.tool_rows.contains_key(text("id"));
                let index = self.tool_row(text("id"));
                if new {
                    self.speculative_tools.push(index);
                }
                let tool = self.tool_at(index);
                if tool.name.is_empty() {
                    text("name").clone_into(&mut tool.name);
                }
                tool.arguments.push_str(text("delta"));
                true
            }
            "tool_call" => {
                let index = self.tool_row(text("call_id"));
                self.speculative_tools.retain(|&draft| draft != index);
                let tool = self.tool_at(index);
                text("name").clone_into(&mut tool.name);
                text("summary").clone_into(&mut tool.summary);
                true
            }
            "tool_card" => {
                self.tool(text("call_id")).card = Some(ToolCard {
                    label: text("label").to_owned(),
                    target: text("target").to_owned(),
                    tone: body["tone"].as_str().map(str::to_owned),
                    body: body["body"].as_str().map(str::to_owned),
                    facts: body["facts"].as_array().cloned().unwrap_or_default(),
                    preview: body["preview"].as_str().map(str::to_owned),
                });
                true
            }
            "tool_output" => {
                // Route by call id: two calls of one tool name each keep their own output. Engines
                // that predate call ids name only the tool, which belongs to the newest running call.
                let name = text("name");
                let call_id = text("call_id");
                let index = if call_id.is_empty() {
                    self.running_tools.iter().rev().copied().find(|&index| {
                        matches!(&self.entries[index], Entry::Tool(tool) if tool.name == name)
                    })
                } else {
                    Some(self.tool_row(call_id))
                };
                match index {
                    Some(index) => {
                        let tool = self.tool_at(index);
                        if tool.name.is_empty() {
                            name.clone_into(&mut tool.name);
                        }
                        tool.output.push_str(text("delta"));
                        true
                    }
                    None => false,
                }
            }
            "tool_result" => {
                let Some(outcome) = event.tool_outcome() else {
                    return false;
                };
                let index = self.tool_row(text("call_id"));
                let tool = self.tool_at(index);
                if tool.name.is_empty() {
                    text("name").clone_into(&mut tool.name);
                }
                self.settle_tool(index, outcome);
                true
            }
            "tool_progress" => {
                // A replace-latest snapshot for one running call; it is meaningless without an id.
                let call_id = text("call_id");
                if call_id.is_empty() {
                    return false;
                }
                let index = self.tool_row(call_id);
                let tool = self.tool_at(index);
                if tool.result.is_some() {
                    return false;
                }
                tool.progress = Some(text("text").to_owned());
                true
            }
            "approval" => {
                let Some(request) = event.approval() else {
                    return false;
                };
                self.approvals
                    .retain(|pending| pending.request.approval_id != request.approval_id);
                self.approvals.push(PendingApproval {
                    request,
                    call_id: body["call_id"].as_str().map(str::to_owned),
                });
                true
            }
            "approval_resolved" => {
                let id = text("approval_id");
                let before = self.approvals.len();
                self.approvals
                    .retain(|pending| pending.request.approval_id != id);
                before != self.approvals.len()
            }
            "question" => {
                self.question = Some(body["request"].clone());
                true
            }
            "question_closed" => {
                let open = self
                    .question
                    .as_ref()
                    .is_some_and(|question| question["question_id"] == body["question_id"]);
                if open {
                    self.question = None;
                }
                open
            }
            "notice" => {
                if self.turn_running
                    && event
                        .request_id()
                        .is_none_or(|id| self.turn_request.is_none_or(|request| request == id))
                {
                    match body["background_wait"]["state"].as_str() {
                        Some("started") => self.waiting_for_background = true,
                        Some("ended") => self.waiting_for_background = false,
                        _ => {}
                    }
                }
                if body["kind"] == "retry" {
                    self.abandon_attempt();
                } else {
                    self.finish_streaming();
                }
                self.entries.push(Entry::Notice(NoticeEntry {
                    message: text("message").to_owned(),
                    kind: body["kind"].as_str().map(str::to_owned),
                    lane: body["lane"].as_str().map(str::to_owned),
                    speech_queued: body["spoken"] == true,
                }));
                true
            }
            "collaboration_turn" => {
                let result = match text("outcome") {
                    "completed" => Ok(&body["result"]),
                    "failed" => Err(body["error"]["message"]
                        .as_str()
                        .unwrap_or("Remote turn failed")
                        .to_owned()),
                    _ => return false,
                };
                if !self.guest_turn || !self.matches_turn(&body["result"]) {
                    // The remote completion is not a response to the tracked local request.
                    self.show_turn_result(result, false);
                } else {
                    self.settle_turn(result);
                }
                true
            }
            "todo" => {
                self.todo = body["tasks"].as_array().cloned().unwrap_or_default();
                true
            }
            "fatal" => {
                self.finish_streaming();
                self.set_turn_running(false);
                self.entries.push(Entry::Error(text("message").to_owned()));
                true
            }
            "active_session" => {
                // A session switch: the engine replays the new session's history next.
                self.switch_session(text("session_id"))
            }
            "replay_message" => {
                self.push_message(&body["message"]);
                true
            }
            _ => false,
        }
    }

    /// The streaming assistant row at the end, started when the last row is anything else.
    fn assistant(&mut self) -> &mut AssistantEntry {
        if !matches!(self.entries.last(), Some(Entry::Assistant(a)) if a.streaming) {
            self.entries.push(Entry::Assistant(AssistantEntry {
                streaming: true,
                ..AssistantEntry::default()
            }));
            self.attempt_rows.push(self.entries.len() - 1);
        }
        match self.entries.last_mut() {
            Some(Entry::Assistant(assistant)) => assistant,
            _ => unreachable!("an assistant row was just ensured"),
        }
    }

    /// The tool row for `call_id`, appended when it is new.
    fn tool(&mut self, call_id: &str) -> &mut ToolEntry {
        let index = self.tool_row(call_id);
        self.tool_at(index)
    }

    /// The index of the tool row for `call_id`, appended when it is new.
    fn tool_row(&mut self, call_id: &str) -> usize {
        if let Some(&index) = self.tool_rows.get(call_id) {
            return index;
        }
        self.finish_streaming();
        self.push_tool(ToolEntry {
            call_id: call_id.to_owned(),
            ..ToolEntry::default()
        })
    }

    /// Append a tool row, index it by call id and track it as running until it settles.
    fn push_tool(&mut self, mut tool: ToolEntry) -> usize {
        if self.batch_closed {
            self.batch += 1;
            self.batch_closed = false;
        }
        tool.batch = self.batch;
        self.batch_used = true;
        let settled = tool.result.is_some();
        let call_id = tool.call_id.clone();
        self.entries.push(Entry::Tool(Box::new(tool)));
        let index = self.entries.len() - 1;
        self.tool_rows.insert(call_id, index);
        if !settled {
            self.running_tools.push(index);
        }
        index
    }

    fn tool_at(&mut self, index: usize) -> &mut ToolEntry {
        match &mut self.entries[index] {
            Entry::Tool(tool) => tool.as_mut(),
            _ => unreachable!("index points at a tool row"),
        }
    }

    fn settle_tool(&mut self, index: usize, outcome: ToolOutcome) {
        let tool = self.tool_at(index);
        tool.result = Some(outcome);
        tool.progress = None;
        self.running_tools.retain(|&running| running != index);
        self.speculative_tools.retain(|&draft| draft != index);
    }

    /// A persisted `dial_provider_tools` record: a settled, display-only tool row. A record the
    /// provider never finished keeps an unknown outcome rather than showing as still running.
    fn push_provider_tool(&mut self, record: &Value) {
        let arguments = match &record["arguments"] {
            Value::Null => String::new(),
            Value::Object(map) if map.is_empty() => String::new(),
            other => other.to_string(),
        };
        let result = match record["is_error"].as_bool() {
            Some(is_error) => ToolOutcome {
                text: record["text"].as_str().unwrap_or_default().to_owned(),
                is_error,
                outcome_known: true,
                status: Some(if is_error { "error" } else { "ok" }.into()),
                ..ToolOutcome::default()
            },
            None => ToolOutcome::default(),
        };
        let index = self.push_tool(ToolEntry {
            call_id: record["id"].as_str().unwrap_or_default().to_owned(),
            name: record["name"].as_str().unwrap_or_default().to_owned(),
            summary: record["summary"].as_str().unwrap_or_default().to_owned(),
            arguments,
            ..ToolEntry::default()
        });
        self.settle_tool(index, result);
    }

    /// A provider retry discarded the attempt streamed so far. Its streaming row is kept, marked
    /// abandoned, and the next attempt's text opens a fresh row. Nothing the abandoned attempt
    /// streamed may stand in for the turn's answer, so the turn's text flag is reset.
    fn abandon_attempt(&mut self) {
        for index in std::mem::take(&mut self.attempt_rows) {
            if let Entry::Assistant(assistant) = &mut self.entries[index] {
                assistant.streaming = false;
                assistant.abandoned = true;
            }
        }
        for index in std::mem::take(&mut self.speculative_tools) {
            let call_id = self.tool_at(index).call_id.clone();
            self.settle_tool(
                index,
                ToolOutcome {
                    text: "Provider retry discarded these arguments before execution".into(),
                    is_error: true,
                    outcome_known: true,
                    status: Some("skipped".into()),
                    effects: Some("none".into()),
                    ..ToolOutcome::default()
                },
            );
            // A provider may reuse a call id in its next attempt.
            self.tool_rows.remove(&call_id);
        }
        self.turn_streamed = false;
        // The retry's calls are a different response from the discarded ones.
        self.end_batch();
    }

    /// Drop every row and the tool routing built over them.
    fn clear_rows(&mut self) {
        self.entries.clear();
        self.tool_rows.clear();
        self.running_tools.clear();
        self.attempt_rows.clear();
        self.speculative_tools.clear();
    }

    /// Make `id` the shown session. A change drops the old session's rows and live prompts; it
    /// returns whether the session changed.
    fn switch_session(&mut self, id: &str) -> bool {
        if self.session_id.as_deref() == Some(id) {
            return false;
        }
        self.session_id = Some(id.to_owned());
        self.clear_rows();
        self.approvals.clear();
        self.question = None;
        self.todo.clear();
        self.set_turn_running(false);
        true
    }

    /// A successful model request is an attempt boundary too. A retry in a later request must
    /// not abandon assistant fragments from earlier completed requests.
    fn end_model_request(&mut self) -> bool {
        self.finish_streaming();
        self.attempt_rows.clear();
        self.end_batch();
        true
    }

    /// The model response behind the current batch is over. Calls can be reported before or
    /// after their response's boundary event, so a boundary closes the batch only once it
    /// holds a call; the next call row then starts a new batch.
    fn end_batch(&mut self) {
        if self.batch_used {
            self.batch_closed = true;
            self.batch_used = false;
        }
    }

    fn finish_streaming(&mut self) {
        for index in self.attempt_rows.iter().copied() {
            if let Entry::Assistant(assistant) = &mut self.entries[index] {
                assistant.streaming = false;
            }
        }
        if let Some(Entry::Assistant(assistant)) = self.entries.last_mut() {
            assistant.streaming = false;
        }
    }

    fn matches_turn(&self, body: &Value) -> bool {
        body["session_id"]
            .as_str()
            .zip(self.session_id())
            .is_none_or(|(id, here)| id == here)
            && (!self.turn_running
                || body["run_id"]
                    .as_str()
                    .zip(self.turn_run_id())
                    .is_none_or(|(id, run)| id == run))
    }

    /// A turn's response: keep its final text when nothing streamed in this turn, report failures.
    fn settle_turn(&mut self, result: Result<&Value, String>) {
        self.finish_streaming();
        let run = self.turn_run_id.take();
        self.set_turn_running(false);
        self.turn_run_id = run.or_else(|| {
            result.as_ref().ok()?["run_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        });
        self.turn_outcome = Some(
            match &result {
                Err(_) => "failed",
                Ok(body) if body["interrupted"] == true => "interrupted",
                Ok(body) if body["step_limit"] == true => "incomplete",
                Ok(body) => body["outcome"].as_str().unwrap_or("unknown"),
            }
            .to_owned(),
        );
        self.attempt_rows.clear();
        let streamed = std::mem::take(&mut self.turn_streamed);
        self.show_turn_result(result, streamed);
    }

    fn show_turn_result(&mut self, result: Result<&Value, String>, streamed: bool) {
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                self.entries.push(Entry::Error(error));
                return;
            }
        };
        let text = result["text"].as_str().unwrap_or_default();
        let speech_queued = !text.trim().is_empty()
            && result["playback_started"] == true
            && result["interrupted"] != true;
        if !streamed && !text.is_empty() {
            let reply = Entry::Assistant(AssistantEntry {
                text: text.to_owned(),
                speech_queued,
                ..AssistantEntry::default()
            });
            // A stopped turn is announced as a notice and also returned as the reply. Show it
            // once, as the reply (as the saved conversation replays it), in the notice's place.
            let announced = self.entries.iter().rposition(|entry| {
                matches!(entry, Entry::Notice(notice) if notice.kind.is_none() && notice.message == text)
            });
            match announced {
                Some(index)
                    if self.entries[index + 1..]
                        .iter()
                        .all(|entry| matches!(entry, Entry::Notice(_))) =>
                {
                    self.entries[index] = reply;
                }
                _ => self.entries.push(reply),
            }
        } else if streamed && !text.is_empty() {
            self.reconcile_streamed_final_answer(text, speech_queued);
        }
        if result["interrupted"] == true {
            self.entries.push(Entry::Notice(NoticeEntry {
                message: "Turn interrupted".into(),
                kind: Some("interrupted".into()),
                lane: Some("alert".into()),
                speech_queued: false,
            }));
        }
    }

    /// Reconcile a streamed turn's trailing assistant rows against the authoritative final `text`.
    ///
    /// Post-`inference_done` completion notes (such as visual-inspection or verification suffixes)
    /// arrive as `text` deltas after the model request closed, which creates a second assistant row
    /// containing only the suffix. Merging those split fragments back into one closing assistant
    /// row prevents the desktop work fold from hiding the real answer above the suffix. Checks the
    /// completion gate runs between the answer and its suffix are the engine's, not model calls, so
    /// they do not end the answer; they stay above it with the rest of the turn's work.
    fn reconcile_streamed_final_answer(&mut self, text: &str, speech_queued: bool) {
        let mut tail_assistants = Vec::new();
        for (index, entry) in self.entries.iter().enumerate().rev() {
            match entry {
                Entry::Tool(tool) if tool.call_id.starts_with("focused-check:") => {}
                Entry::User(_) | Entry::Tool(_) => break,
                Entry::Assistant(answer) if !answer.abandoned => tail_assistants.push(index),
                _ => {}
            }
        }
        tail_assistants.reverse();

        if tail_assistants.len() >= 2 {
            let combined: String = tail_assistants
                .iter()
                .filter_map(|&i| match &self.entries[i] {
                    Entry::Assistant(a) => Some(a.text.as_str()),
                    _ => None,
                })
                .collect();
            if combined.trim() == text.trim() {
                let mut combined_reasoning = String::new();
                for &i in &tail_assistants {
                    if let Entry::Assistant(a) = &self.entries[i]
                        && !a.reasoning.is_empty()
                    {
                        if !combined_reasoning.is_empty() {
                            combined_reasoning.push('\n');
                        }
                        combined_reasoning.push_str(&a.reasoning);
                    }
                }
                let keep = *tail_assistants.last().expect("len >= 2");
                if let Entry::Assistant(answer) = &mut self.entries[keep] {
                    answer.text = combined;
                    answer.reasoning = combined_reasoning;
                    answer.streaming = false;
                    if speech_queued {
                        answer.speech_queued = true;
                    }
                }
                for &remove in tail_assistants[..tail_assistants.len() - 1].iter().rev() {
                    self.entries.remove(remove);
                }
                return;
            }
        }

        let last_non_empty = tail_assistants.iter().rev().copied().find(
            |&i| matches!(&self.entries[i], Entry::Assistant(a) if !a.text.trim().is_empty()),
        );
        match last_non_empty {
            None => {
                // Earlier steps streamed narration before tool calls, but the final answer was not
                // streamed after the last tool. Show the authoritative response text in chat.
                self.entries.push(Entry::Assistant(AssistantEntry {
                    text: text.to_owned(),
                    speech_queued,
                    ..AssistantEntry::default()
                }));
            }
            Some(index) if speech_queued => {
                if let Entry::Assistant(answer) = &mut self.entries[index]
                    && answer.text.trim() == text.trim()
                {
                    answer.speech_queued = true;
                }
            }
            Some(_) => {}
        }
    }

    /// One persisted chat message (OpenAI-style `role`, `content`, `tool_calls`, `tool_call_id`).
    fn push_message(&mut self, message: &Value) {
        match message["role"].as_str() {
            Some("user") => {
                let (text, images) = content_text(&message["content"]);
                match harness_kind(message, &text) {
                    None => {
                        self.entries.push(Entry::User(UserEntry {
                            text,
                            images,
                            identity_name: message["dial_identity_name"]
                                .as_str()
                                .map(str::to_owned),
                        }));
                        if let Some(summary) = message["dial_omni"].as_str() {
                            self.entries.push(Entry::Notice(NoticeEntry {
                                message: format!("Omni · {summary}"),
                                kind: Some("omni".into()),
                                lane: Some("divider".into()),
                                speech_queued: false,
                            }));
                        }
                    }
                    Some(Harness::Hidden) => {}
                    Some(Harness::Compaction) => self.entries.push(Entry::Notice(NoticeEntry {
                        message: "Earlier conversation was compacted".into(),
                        kind: Some("compaction".into()),
                        lane: Some("divider".into()),
                        speech_queued: false,
                    })),
                    Some(Harness::Notice(kind)) => {
                        let text = strip_notice_tags(&text);
                        if !text.is_empty() {
                            self.entries.push(Entry::Notice(NoticeEntry {
                                message: text,
                                kind: Some(kind.into()),
                                lane: Some("context".into()),
                                speech_queued: false,
                            }));
                        }
                    }
                }
            }
            Some("assistant") => {
                let (text, _) = content_text(&message["content"]);
                let reasoning = message["reasoning_content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                // Tools a provider's own harness ran (agy) came before its answer, as one batch.
                if let Some(tools) = message["dial_provider_tools"].as_array() {
                    self.end_batch();
                    for tool in tools {
                        self.push_provider_tool(tool);
                    }
                }
                if !text.is_empty() || !reasoning.is_empty() {
                    self.entries.push(Entry::Assistant(AssistantEntry {
                        text,
                        reasoning,
                        streaming: false,
                        abandoned: false,
                        speech_queued: false,
                    }));
                }
                // One recorded assistant message is one response: its calls are one batch.
                self.end_batch();
                for call in message["tool_calls"].as_array().into_iter().flatten() {
                    let function = &call["function"];
                    let arguments = match &function["arguments"] {
                        Value::String(text) => text.clone(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    self.push_tool(ToolEntry {
                        call_id: call["id"].as_str().unwrap_or_default().to_owned(),
                        name: function["name"].as_str().unwrap_or_default().to_owned(),
                        arguments,
                        ..ToolEntry::default()
                    });
                }
            }
            Some("tool") => {
                let (text, _) = content_text(&message["content"]);
                let index = self.tool_row(message["tool_call_id"].as_str().unwrap_or_default());
                self.settle_tool(index, tool_outcome(message, text));
            }
            _ => {}
        }
    }
}

/// Preserve structured outcomes when available; legacy persisted content alone cannot prove
/// that a tool succeeded. Never infer success or failure from human-readable output text.
fn tool_outcome(body: &Value, text: String) -> ToolOutcome {
    let status = body["status"]
        .as_str()
        .or_else(|| body["dial_execution_status"].as_str())
        .map(str::to_owned);
    let explicit_error = body["is_error"].as_bool();
    let status_error = match status.as_deref() {
        Some("ok") => Some(false),
        Some("error" | "blocked" | "skipped" | "timeout" | "aborted") => Some(true),
        _ => None,
    };
    let outcome_known = explicit_error.is_some() || status_error.is_some();
    ToolOutcome {
        text,
        outcome_known,
        is_error: explicit_error.unwrap_or(false)
            || status_error.unwrap_or(false)
            || !outcome_known,
        status,
        effects: body["effects"]
            .as_str()
            .or_else(|| body["dial_execution"]["effects"].as_str())
            .map(str::to_owned),
        changed_paths: strings(
            body.get("changed_paths")
                .unwrap_or(&body["dial_execution"]["changed_paths"]),
        ),
        process: body
            .get("process")
            .or_else(|| body["dial_execution"].get("process"))
            .filter(|process| process.is_object())
            .cloned(),
        data: body
            .get("data")
            .filter(|data| !data.is_null())
            .or_else(|| body.get("dial_verify").filter(|data| data.is_object()))
            .cloned(),
    }
}

/// Text of a string or content-part array, and the number of image parts.
fn content_text(content: &Value) -> (String, usize) {
    match content {
        Value::String(text) => (text.clone(), 0),
        Value::Array(parts) => {
            let mut text = String::new();
            let mut images = 0;
            for part in parts {
                match part["type"].as_str() {
                    Some("text") => text.push_str(part["text"].as_str().unwrap_or_default()),
                    Some("image_url" | "image") => images += 1,
                    _ => {}
                }
            }
            (text, images)
        }
        _ => (String::new(), 0),
    }
}

/// How a user-role record the harness wrote (summaries, carried context, reminders, worker
/// results) is shown. Such records are never the user's words.
enum Harness {
    Hidden,
    Compaction,
    Notice(&'static str),
}

/// Marker keys of harness-written user-role records, with how each is shown. Mirrors the
/// terminal transcript's replay classification.
const HARNESS_MARKERS: &[(&str, Option<&str>)] = &[
    ("dial_compaction_summary", Some("compaction")),
    ("dial_compaction_notes", Some("compaction")),
    ("dial_compaction_files", Some("compaction")),
    ("dial_compaction_critical", Some("compaction")),
    ("dial_snapcompact", Some("compaction")),
    ("dial_branch_summary", Some("compaction")),
    ("dial_context_rollover", Some("compaction")),
    ("dial_continuation", Some("continue")),
    ("dial_generated_user", Some("continue")),
    ("dial_exploration_reminder", Some("investigation")),
    ("dial_worker_result", Some("subagent")),
    ("dial_side_result", Some("subagent")),
    ("dial_reminder", Some("recovery")),
    ("dial_companion_notice", None),
    ("dial_transient", None),
    ("dial_portable_rules", None),
    ("dial_context_notes", None),
];

/// Harness corrections sent as unmarked user messages; their opening words are controller-owned.
const HARNESS_PREFIXES: &[&str] = &[
    "<dial-notice",
    "Your tool call was unreadable:",
    "That looked like a tool call written as plain text",
];

/// The legacy unmarked compaction frame (`Session::compaction_message`).
const COMPACTION_FRAME: &str =
    "<summary>\nSummary of the earlier conversation (older messages were compacted away):\n";

fn harness_kind(message: &Value, text: &str) -> Option<Harness> {
    let marked = HARNESS_MARKERS.iter().find(|(key, _)| {
        message
            .get(*key)
            .is_some_and(|value| !value.is_null() && *value != false)
    });
    if let Some((_, kind)) = marked {
        return Some(match kind {
            None => Harness::Hidden,
            Some("compaction") => Harness::Compaction,
            Some(kind) => Harness::Notice(kind),
        });
    }
    if message["dial_structured_text"] == true {
        return None; // Explicitly admitted human text, even if it quotes a harness frame.
    }
    if text.starts_with(COMPACTION_FRAME) {
        return Some(Harness::Compaction);
    }
    let trimmed = text.trim_start();
    HARNESS_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
        .then_some(Harness::Notice("recovery"))
}

/// Whether a persisted user-role record was written by the harness rather than typed by the
/// user. [`Conversation`] never shows such a record as an [`Entry::User`] row.
pub fn is_harness_message(message: &Value) -> bool {
    message["role"] == "user"
        && harness_kind(message, &content_text(&message["content"]).0).is_some()
}

/// `text` without the `<dial-notice …>` envelope tags.
fn strip_notice_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let next_tag = |s: &str| {
        [s.find("<dial-notice"), s.find("</dial-notice")]
            .into_iter()
            .flatten()
            .min()
    };
    while let Some(at) = next_tag(rest) {
        out.push_str(&rest[..at]);
        rest = rest[at..].split_once('>').map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out.trim().to_owned()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests;
