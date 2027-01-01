//! The snapshot the web UI renders: everything on screen, as plain serializable data.
//!
//! The UI never interprets wire data itself. Display decisions that need engine knowledge (tool
//! states, labels, relative paths, session timestamps) are made here, where they are tested.

use crate::engine::QuestionRef;
use crate::model::{Connection, Model, ModelOption};
use crate::settings::SettingsView;
use crate::tabs::{Activity, ActivityState};
use crate::time;
use dial_client::{Entry, ToolEntry};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[cfg(test)]
mod tests;

/// The project the engine works in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    /// Absolute path.
    pub root: String,
    /// Path as shown, with the home directory as `~`.
    pub display: String,
    /// Last path component.
    pub name: String,
}

impl Workspace {
    /// Describe `root`; `home` abbreviates it when it lies inside the home directory. The shown
    /// path drops the Windows verbatim prefix `canonicalize` adds (`\\?\C:\…`); `root` keeps it.
    pub fn new(root: &str, home: Option<&str>) -> Self {
        let shown = without_verbatim(root);
        let home = home.map(without_verbatim);
        let home = home
            .as_deref()
            .map(|h| h.trim_end_matches(['/', '\\']))
            .filter(|h| !h.is_empty());
        let display = match home.and_then(|home| shown.strip_prefix(home)) {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("~{rest}"),
            _ => shown.into_owned(),
        };
        let name = root
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .filter(|n| !n.is_empty())
            .unwrap_or(root)
            .to_owned();
        Self {
            root: root.to_owned(),
            display,
            name,
        }
    }

    /// `path` relative to the workspace when it lies inside it. Either side may carry the
    /// Windows verbatim prefix (`\\?\C:\…`) that `canonicalize` adds.
    pub fn relative<'a>(&self, path: &'a str) -> &'a str {
        let root = self.root.as_str();
        let plain_root = without_verbatim(root);
        let plain_path = path
            .strip_prefix(r"\\?\")
            .filter(|p| !p.starts_with(r"UNC\"))
            .unwrap_or(path);
        [(path, root), (plain_path, plain_root.as_ref())]
            .into_iter()
            .find_map(|(path, root)| {
                path.strip_prefix(root)
                    .and_then(|rest| rest.strip_prefix('/').or(rest.strip_prefix('\\')))
                    .filter(|rest| !root.is_empty() && !rest.is_empty())
            })
            .unwrap_or(path)
    }
}

/// `\\?\C:\x` as `C:\x` and `\\?\UNC\server\share` as `\\server\share`, for display.
fn without_verbatim(path: &str) -> std::borrow::Cow<'_, str> {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}").into();
    }
    path.strip_prefix(r"\\?\").unwrap_or(path).into()
}

/// Connection state as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConnectionView {
    Starting,
    Live {
        model: String,
        engine_version: Option<String>,
    },
    Preview,
    Failed {
        error: String,
        /// What the UI offers to fix it: install the engine, update it, or reconnect.
        problem: crate::updates::EngineProblem,
        /// The next step, when the operating system's refusal names the cause.
        hint: Option<&'static str>,
    },
    Ended,
}

impl From<&Connection> for ConnectionView {
    fn from(connection: &Connection) -> Self {
        match connection {
            Connection::Starting => Self::Starting,
            Connection::Live {
                model,
                engine_version,
            } => Self::Live {
                model: model.clone(),
                engine_version: engine_version.clone(),
            },
            Connection::Preview => Self::Preview,
            Connection::Failed(error) => Self::Failed {
                error: error.clone(),
                problem: crate::updates::classify_failure(error),
                hint: crate::updates::failure_hint(error, cfg!(windows)),
            },
            Connection::Ended => Self::Ended,
        }
    }
}

/// One sidebar row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub id: String,
    pub title: String,
    /// "3h ago · 12 messages".
    pub meta: String,
    /// The latest request, for the hover preview.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_message: String,
    pub empty: bool,
    pub open_elsewhere: bool,
    pub pinned: bool,
    /// The session on screen.
    pub selected: bool,
    /// A turn runs in it, on screen or in the background.
    pub running: bool,
    /// An approval or a question in it waits for the user.
    pub waiting: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) activity: Option<ActivityState>,
}

/// One conversation row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EntryView {
    User {
        text: String,
        images: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        identity_name: Option<String>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        voice: bool,
    },
    Assistant {
        text: String,
        reasoning: String,
        streaming: bool,
        abandoned: bool,
        speech_queued: bool,
    },
    Tool(Box<ToolView>),
    Received {
        sender: String,
        text: String,
        source: ReceivedSource,
    },
    Notice {
        message: String,
        lane: Option<String>,
        notice_kind: Option<String>,
        speech_queued: bool,
    },
    Error {
        message: String,
    },
}

/// Older arrival notices carry only a worker preview, or just the peer's id. Modern delivery
/// events and journal records have the text itself. Never invent missing content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReceivedSource {
    Live,
    WorkerNotice,
    PeerNotice,
    Journal,
}

/// How a tool call settled. An unknown outcome is never shown as success.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolState {
    Running,
    Succeeded,
    Failed,
    Unknown,
}

impl ToolState {
    pub fn of(tool: &ToolEntry) -> Self {
        match tool.result.as_ref().map(|r| r.succeeded()) {
            None => Self::Running,
            Some(Some(true)) => Self::Succeeded,
            Some(Some(false)) => Self::Failed,
            Some(None) => Self::Unknown,
        }
    }
}

/// A captioned block of text in an expanded tool row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub caption: &'static str,
    pub text: String,
}

/// Display-only classification. A card's label may be localized, shared by several actions,
/// or supplied by an extension; neither it nor a public family name is a permission selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolActivity {
    Read,
    Inspect,
    Search,
    Write,
    Edit,
    Run,
    Jobs,
    Verify,
    VerifyPlan,
    Web,
    WebSearch,
    Image,
    Plan,
    Workers,
    Ask,
    Other,
}

impl ToolActivity {
    fn of(name: &str, args: &Value) -> Self {
        use ToolActivity::*;
        let action = args
            .get("action")
            .map(|value| value.as_str().unwrap_or_default());
        match (name, action) {
            ("read", None | Some("file")) if args["fetch"] == true => Web,
            ("read", None | Some("file")) | ("view" | "open", _) => Read,
            ("read", Some("inspect" | "dependency")) | ("inspect" | "dep_source", _) => Inspect,
            ("search", Some("paths" | "text" | "structure" | "ranked"))
            | (
                "search.paths" | "search.text" | "find" | "grep" | "glob" | "ast_search" | "list",
                _,
            ) => Search,
            ("write" | "create", _) => Write,
            ("edit", None | Some("modify" | "structural" | "revert"))
            | ("ast_edit" | "revert_edit" | "delete" | "move", _) => Edit,
            ("notebook", Some("read")) => Read,
            ("notebook", Some("edit" | "insert" | "delete" | "move")) => Edit,
            ("verify", _) if args["plan"] == true => VerifyPlan,
            ("verify", _) => Verify,
            ("bash", _) | ("shell", None | Some("run")) if args["check"] == true => Verify,
            ("bash" | "run", _) | ("shell", None | Some("run")) => Run,
            ("bg" | "background", None | Some("start")) | ("jobs", Some("start")) => Run,
            ("bg" | "background" | "jobs" | "monitor", _) => Jobs,
            ("web_search" | "search_web", _) => WebSearch,
            ("web_fetch" | "fetch" | "web", _) => Web,
            ("image_gen", _) | ("image_generate", Some("generate")) => Image,
            (
                "plan" | "todo" | "todos" | "update_plan" | "todo_write" | "finish" | "plan.finish",
                _,
            ) => Plan,
            ("agent" | "task" | "delegate", _) => Workers,
            ("ask", None | Some("questions" | "directory"))
            | ("question" | "request_directory", _) => Ask,
            _ => Other,
        }
    }
}

/// Compact transcript status; the expanded row still holds the original receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TranscriptOutcome {
    ToolError,
    InvalidInvocation,
    UnsupportedOperation,
    ProviderUnavailable,
    Cancelled,
    ExpectedExit,
    Blocked,
    Skipped,
    TimedOut,
    Aborted,
    CommandFailed,
    CommandSucceeded,
    CheckFailed,
    CheckPassed,
    CheckReused,
    CheckIncomplete,
}

fn transcript_outcome(
    tool: &ToolEntry,
    args: &Value,
    activity: ToolActivity,
) -> (Option<TranscriptOutcome>, Option<String>) {
    use TranscriptOutcome::*;
    let Some(result) = &tool.result else {
        return (None, None);
    };
    let Some(ok) = result.succeeded() else {
        return (None, None);
    };
    let process = result.process.as_ref();
    let stopped = match result.status.as_deref() {
        Some("blocked") => Some(Blocked),
        Some("skipped") => Some(Skipped),
        Some("timeout") => Some(TimedOut),
        _ if process.is_some_and(|p| p["cancelled"] == true) => Some(Cancelled),
        _ if process.is_some_and(|p| p["timed_out"] == true) => Some(TimedOut),
        Some("aborted") => Some(Aborted),
        _ => None,
    };
    if stopped.is_some() {
        return (stopped, None);
    }
    // Classify only typed refusals, never a diagnostic printed by a command.
    if !ok
        && process.is_none()
        && let Some(data) = &result.data
    {
        let form = &data["call_form"];
        let refusal = match form["kind"].as_str().filter(|_| form["executed"] == false) {
            Some("schema" | "malformed_arguments" | "invalid_arguments" | "batch_contract") => {
                Some(InvalidInvocation)
            }
            Some("unknown_tool") => Some(UnsupportedOperation),
            _ => match (tool.name.as_str(), data["error_kind"].as_str()) {
                ("web_search", Some("invalid_invocation")) => Some(InvalidInvocation),
                ("eval", Some("unsupported_operation")) => Some(UnsupportedOperation),
                ("web_search", Some("provider_unavailable")) => Some(ProviderUnavailable),
                ("web_search", Some("cancelled")) => Some(Cancelled),
                _ => None,
            },
        };
        if refusal.is_some() {
            return (refusal, None);
        }
    }
    if tool.name == "verify" && activity == ToolActivity::Verify {
        if let Some(rows) = result.data.as_ref().and_then(|d| d["results"].as_array())
            && !rows.is_empty()
        {
            let ran = |row: &Value| row["ran"] == true && row["reused"] != true;
            let failed = |row: &Value| {
                ran(row)
                    && matches!(
                        row["status"].as_str(),
                        Some("code_failed" | "failed_unknown_cause")
                    )
            };
            let passed =
                |row: &Value| row["status"] == "passed" && (ran(row) || row["reused"] == true);
            let outcome = if rows.iter().any(failed) {
                CheckFailed
            } else if ok && rows.iter().all(passed) {
                if rows.iter().any(ran) {
                    CheckPassed
                } else {
                    CheckReused
                }
            } else {
                CheckIncomplete
            };
            // `verify targets:["failed"]` reruns only the failed commands from a larger batch.
            let key = if (outcome == CheckFailed && rows.iter().all(|r| failed(r) || passed(r)))
                || outcome == CheckPassed
            {
                rows.iter()
                    .filter(|r| {
                        if outcome == CheckFailed {
                            failed(r)
                        } else {
                            ran(r)
                        }
                    })
                    .map(|r| r["command"].as_str().filter(|s| !s.is_empty()))
                    .collect::<Option<Vec<_>>>()
                    .map(|mut commands| {
                        commands.sort_unstable();
                        serde_json::json!(["verify", commands]).to_string()
                    })
            } else {
                None
            };
            return (Some(outcome), key);
        }
        return (Some(if ok { CheckIncomplete } else { ToolError }), None);
    }
    if matches!(tool.name.as_str(), "bash" | "shell" | "run")
        && let Some(process) = &result.process
        && process["started"] == true
    {
        let exit = process["exit_code"].as_i64();
        // An explicitly accepted inspection exit is not a pass, a successful
        // rerun, or evidence of what the command found.
        if ok
            && activity == ToolActivity::Run
            && process["signal"].is_null()
            && let Some(code @ 1..=255) = exit
            && result
                .data
                .as_ref()
                .and_then(|d| d["expected_exit_codes"].as_array())
                .is_some_and(|codes| codes.iter().any(|v| v.as_i64() == Some(code)))
        {
            return (Some(ExpectedExit), None);
        }
        let (success, failure) = if activity == ToolActivity::Verify {
            (CheckPassed, CheckFailed)
        } else {
            (CommandSucceeded, CommandFailed)
        };
        let key = args["command"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|cmd| {
                serde_json::json!([
                    "command",
                    cmd,
                    args["cwd"],
                    activity == ToolActivity::Verify
                ])
                .to_string()
            });
        return match (ok, exit, process["signal"].is_number()) {
            (true, Some(0), false) => (Some(success), key),
            (false, Some(code), _) if code != 0 => (Some(failure), key),
            (false, _, true) => (Some(failure), key),
            _ => ((!ok).then_some(ToolError), None),
        };
    }
    ((!ok).then_some(ToolError), None)
}

/// Only project the search fields the transcript needs, never arbitrary provider data.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, Serialize)]
pub struct SearchEvidence {
    provider: Option<String>,
    note: Option<String>,
    cached: bool,
    intent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    locked: Option<String>,
    results: Vec<SearchSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, Serialize)]
struct SearchSource {
    title: String,
    url: String,
    snippet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<SearchOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, Serialize)]
struct SearchOrigin {
    branch: String,
    provider: Option<String>,
    cached: bool,
}

impl SearchEvidence {
    fn from_call(tool: &ToolEntry, activity: ToolActivity) -> Option<Box<Self>> {
        let result = tool.result.as_ref()?;
        if activity != ToolActivity::WebSearch || result.succeeded() != Some(true) {
            return None;
        }
        let data = result.data.as_ref()?;
        // Empty, malformed or oversized receipts still have the original output block.
        if !(1..=20).contains(&data["results"].as_array()?.len()) {
            return None;
        }
        serde::Deserialize::deserialize(data).ok()
    }
}

/// One tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolView {
    /// Stable key for UI state such as expansion.
    pub key: String,
    pub tool_id: String,
    pub label: String,
    /// Semantic activity for fold summaries and actions; independent of the engine/card label.
    pub activity: ToolActivity,
    pub target: String,
    /// Card tone: `tools`, `shell`, `edit`, `connect` or `workers`.
    pub tone: Option<String>,
    pub check: bool,
    pub state: ToolState,
    pub outcome: Option<TranscriptOutcome>,
    pub retry_key: Option<String>,
    /// Live progress while running.
    pub progress: Option<String>,
    /// Ephemeral preview, separate from the raw arguments and any committed diff.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit_preview: Option<String>,
    /// The card preview, else pretty-printed arguments.
    pub input: Option<Block>,
    /// The result text, else live output.
    pub output: Option<Block>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<Box<SearchEvidence>>,
    /// Changed files, relative to the workspace.
    pub changed_paths: Vec<String>,
    /// `changed_paths` were found by comparing the project around a shell command, not reported by
    /// the tool, so another process may have written them.
    pub paths_observed: bool,
    /// Lines each changed file gained and lost, when the call reported them (relative paths).
    pub line_counts: Vec<LineCount>,
    /// Absolute paths of images the call produced or viewed, shown inline in the row.
    pub images: Vec<String>,
    /// Warnings about the outcome ("status: timeout", "side effects unknown").
    pub facts: Vec<String>,
    /// Requested utterance, independent of whether playback succeeded. Use `state` and
    /// `outcome` for the call's status.
    pub spoken: Option<String>,
    /// Wiring or a firmware result, drawn as a card in place of the row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<crate::boards::Card>,
    /// The model response that requested the call; calls with the same number were batched.
    pub batch: u32,
}

/// One changed file's line totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LineCount {
    pub path: String,
    pub added: u64,
    pub removed: u64,
}

impl ToolView {
    pub fn new(index: usize, tool: &ToolEntry, workspace: &Workspace) -> Self {
        let args = serde_json::from_str::<Value>(&tool.arguments).unwrap_or(Value::Null);
        // Non-streamed calls may have no argument deltas. A settled plan receipt still
        // identifies discovery and must not be counted as a check that passed.
        let activity = if tool.name == "verify"
            && tool
                .result
                .as_ref()
                .and_then(|r| r.data.as_ref())
                .is_some_and(|data| data["mode"] == "plan" && data["ran"] == false)
        {
            ToolActivity::VerifyPlan
        } else {
            ToolActivity::of(&tool.name, &args)
        };
        let card = tool.card.as_ref();
        let label = card
            .map(|c| c.label.as_str())
            .filter(|l| !l.is_empty())
            .or(Some(tool.name.as_str()).filter(|n| !n.is_empty()))
            .unwrap_or("tool")
            .to_owned();
        // Calls replayed without a card (or a summary) still name what they act on in their
        // arguments; without this the row reads as a bare tool name.
        let target = card
            .map(|c| c.target.as_str())
            .filter(|t| !t.is_empty())
            .or(Some(tool.summary.as_str()).filter(|s| !s.trim().is_empty()))
            .map(str::to_owned)
            .unwrap_or_else(|| argument_target(&args));
        // An edit's hunks say what changed; its patch arguments and line-numbered receipt do not.
        let diff = tool.result.as_ref().and_then(|r| change_preview(&r.text));
        let input = match card.and_then(|c| c.preview.as_deref()) {
            _ if diff.is_some() => None,
            Some(preview) => Some(Block {
                caption: "preview",
                text: preview.to_owned(),
            }),
            None if !tool.arguments.trim().is_empty() => Some(Block {
                caption: "arguments",
                text: if args.is_null() {
                    tool.arguments.clone()
                } else {
                    serde_json::to_string_pretty(&args).unwrap_or_else(|_| tool.arguments.clone())
                },
            }),
            None => None,
        };
        let output = match &tool.result {
            _ if diff.is_some() => diff.map(|text| Block {
                caption: "diff",
                text,
            }),
            Some(result) if !result.text.trim().is_empty() => Some(Block {
                caption: "result",
                text: result.text.clone(),
            }),
            _ if !tool.output.trim().is_empty() => Some(Block {
                caption: "output",
                text: tool.output.clone(),
            }),
            _ => None,
        };
        let mut facts = Vec::new();
        let mut changed_paths = Vec::new();
        let mut paths_observed = false;
        if let Some(result) = &tool.result {
            paths_observed = result.changed_paths.is_empty() && !result.observed_paths.is_empty();
            changed_paths = result
                .changed_paths
                .iter()
                .chain(&result.observed_paths)
                .map(|p| workspace.relative(p).to_owned())
                .collect();
            if let Some(status) = result.status.as_deref().filter(|s| *s != "ok") {
                facts.push(format!("status: {status}"));
            }
            if let Some(code) = result
                .process
                .as_ref()
                .and_then(|p| p["exit_code"].as_i64())
                && code != 0
            {
                facts.push(format!("exit code: {code}"));
            }
            if result.effects.as_deref() == Some("unknown") {
                facts.push("side effects unknown".to_owned());
            }
        }
        let line_counts = tool
            .result
            .as_ref()
            .map(|result| line_counts(result, workspace))
            .unwrap_or_default();
        let (outcome, retry_key) = transcript_outcome(tool, &args, activity);
        Self {
            key: if tool.call_id.is_empty() {
                format!("tool:{index}")
            } else {
                format!("tool:{}", tool.call_id)
            },
            tool_id: tool.name.clone(),
            label,
            target,
            activity,
            check: activity == ToolActivity::Verify,
            tone: card.and_then(|c| c.tone.clone()),
            state: ToolState::of(tool),
            outcome,
            retry_key,
            progress: tool.progress.clone().filter(|_| tool.result.is_none()),
            edit_preview: tool.edit_preview.clone(),
            input,
            output,
            search: SearchEvidence::from_call(tool, activity),
            images: shown_images(tool, workspace, activity, &args),
            changed_paths,
            paths_observed,
            line_counts,
            facts,
            spoken: spoken_text(&tool.name, &args),
            board: crate::boards::card(
                &tool.name,
                &args,
                tool.result.as_ref().map(|r| (r.is_error, r.text.as_str())),
                ToolState::of(tool) == ToolState::Running,
            ),
            batch: tool.batch,
        }
    }
}

/// The first argument that identifies what a call acts on, as one line, for calls that
/// arrived without a card or summary. Empty when no such argument exists.
fn argument_target(args: &Value) -> String {
    const FIELDS: [&str; 9] = [
        "command",
        "query",
        "pattern",
        "path",
        "file_path",
        "url",
        "name",
        "action",
        "description",
    ];
    let first = FIELDS
        .iter()
        .filter_map(|field| args[*field].as_str())
        .map(str::trim)
        .find(|value| !value.is_empty());
    match first {
        Some(value) => value.split_whitespace().collect::<Vec<_>>().join(" "),
        None => match args["paths"].as_array().map(Vec::len) {
            Some(1) => args["paths"][0].as_str().unwrap_or_default().to_owned(),
            Some(n) if n > 1 => format!("{n} paths"),
            _ => String::new(),
        },
    }
}

/// The text a speech call speaks: `speech` with `action: speak`, or the legacy `tts`.
fn spoken_text(name: &str, args: &Value) -> Option<String> {
    let speaks = match name {
        "tts" | "speech.speak" => true,
        "speech" => args.get("action").is_none_or(|a| a == "speak"),
        _ => false,
    };
    let text = args["text"].as_str()?.trim();
    (speaks && !text.is_empty()).then(|| text.to_owned())
}

/// The line totals an edit or write reported: its `line_counts` data, or for older results the
/// `change preview (+A -R lines)` header of a single-file change (the header counts the whole
/// change even when its hunks were cut short).
fn line_counts(result: &dial_client::ToolOutcome, workspace: &Workspace) -> Vec<LineCount> {
    let reported = result
        .data
        .as_ref()
        .and_then(|data| data["line_counts"].as_array())
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    Some(LineCount {
                        path: workspace.relative(entry["path"].as_str()?).to_owned(),
                        added: entry["added"].as_u64()?,
                        removed: entry["removed"].as_u64()?,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !reported.is_empty() || result.changed_paths.len() != 1 {
        return reported;
    }
    const HEADER: &str = "\nchange preview (+";
    let Some((_, rest)) = result.text.split_once(HEADER) else {
        return reported;
    };
    if rest.contains(HEADER) {
        return reported;
    }
    let counts = rest.split_once(" -").and_then(|(added, rest)| {
        let (removed, _) = rest.split_once(" lines)")?;
        Some((added.parse().ok()?, removed.parse().ok()?))
    });
    counts
        .map(|(added, removed)| {
            vec![LineCount {
                path: workspace.relative(&result.changed_paths[0]).to_owned(),
                added,
                removed,
            }]
        })
        .unwrap_or_default()
}

/// The unified hunks the engine appends to an `edit` or `write` result after its
/// `change preview (+A -R lines)` header, without the header or any notes that follow. A result
/// covering several files keeps its full text, which names each file.
fn change_preview(text: &str) -> Option<String> {
    const HEADER: &str = "\nchange preview (";
    let start = text.find(HEADER)? + 1;
    if text[start..].contains(HEADER) {
        return None;
    }
    let hunks: Vec<&str> = text[start..]
        .lines()
        .skip(1)
        .take_while(|line| {
            line.starts_with("@@")
                || line.starts_with([' ', '+', '-'])
                || (line.starts_with("[diff preview truncated")
                    || line.starts_with("[final newline"))
        })
        .collect();
    hunks
        .first()
        .is_some_and(|line| line.starts_with("@@"))
        .then(|| hunks.join("\n"))
}

/// Inline pictures per row, so a command that writes many images stays readable.
const MAX_ROW_IMAGES: usize = 8;

/// Images a settled, successful call shows inline, in order, inside the workspace only: the
/// image files it wrote (`changed_paths`), the images a file reader viewed (its `Image: <path> (N
/// bytes; …)` lines), and for an image generator in history without changed paths, the requested
/// `output`. A known failure shows none.
fn shown_images(
    tool: &ToolEntry,
    workspace: &Workspace,
    activity: ToolActivity,
    args: &Value,
) -> Vec<String> {
    let Some(result) = tool.result.as_ref() else {
        return Vec::new();
    };
    if result.succeeded() == Some(false) || workspace.root.is_empty() {
        return Vec::new();
    }
    let root = std::path::Path::new(&workspace.root);
    let inside = |path: &str| -> Option<String> {
        let path = std::path::Path::new(path);
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        let contained = absolute.starts_with(root)
            && absolute
                .components()
                .all(|c| !matches!(c, std::path::Component::ParentDir));
        (contained && crate::attachments::image_mime(&absolute).is_some())
            .then(|| absolute.to_string_lossy().into_owned())
    };
    let viewed = (activity == ToolActivity::Read && tool.name == "read")
        .then(|| result.text.lines().filter_map(viewed_image))
        .into_iter()
        .flatten();
    let mut images: Vec<String> = Vec::new();
    if let Some(data) = &result.data {
        let uris = data["artifact"]["uri"].as_str().into_iter().chain(
            data["dial_images"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r["uri"].as_str()),
        );
        for uri in uris {
            if uri
                .strip_prefix("artifact://")
                .is_some_and(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
                && !images.iter().any(|i| i == uri)
            {
                images.push(uri.to_owned());
                if images.len() == MAX_ROW_IMAGES {
                    return images;
                }
            }
        }
    }
    for path in result
        .changed_paths
        .iter()
        .map(String::as_str)
        .chain(viewed)
    {
        if let Some(path) = inside(path).filter(|p| !images.contains(p)) {
            images.push(path);
        }
    }
    if images.is_empty() && activity == ToolActivity::Image {
        images.extend(args["output"].as_str().and_then(inside));
    }
    images.truncate(MAX_ROW_IMAGES);
    images
}

/// The path in a `read` receipt for an image file: `Image: <path> (<N> bytes; …)`. Converted
/// sources (SVG, HEIC, PDF pages) have other wording and are not shown.
fn viewed_image(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("Image: ")?;
    let (path, detail) = rest.rsplit_once(" (")?;
    let (count, _) = detail.split_once(" bytes;")?;
    count.chars().all(|c| c.is_ascii_digit()).then_some(path)
}

/// A pending approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalView {
    pub approval_id: String,
    pub tool: String,
    pub summary: String,
    pub preview: Option<crate::model::ApprovalPreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<dial_core::runtime::operation::OperationView>,
}

/// The open `ask` request: one or more questions answered together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionView {
    /// Identity the answer refers to; empty when the request cannot be answered from here.
    pub id: String,
    pub items: Vec<QuestionItemView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<dial_core::runtime::operation::OperationView>,
}

/// One question of an `ask` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionItemView {
    pub id: String,
    pub header: Option<String>,
    pub text: String,
    pub options: Vec<QuestionOptionView>,
    /// Several options may be chosen.
    pub multi: bool,
    /// Index of the option the agent suggests.
    pub recommended: Option<usize>,
}

/// One choice offered for a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOptionView {
    pub label: String,
    pub description: Option<String>,
    pub preview: Option<String>,
}

/// One plan item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    pub text: String,
    /// `completed`, `in_progress`, `pending`, `abandoned`, `cancelled` or `blocked`.
    pub status: String,
}

/// One changed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeView {
    /// Absolute path.
    pub path: String,
    /// Directory relative to the workspace, with a trailing separator, or empty.
    pub dir: String,
    pub name: String,
    pub revision: usize,
}

/// Tool calls by state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsView {
    pub running: usize,
    pub succeeded: usize,
    pub failed: usize,
}

/// The model in force and its reasoning controls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelView {
    /// Empty while the engine has only named the model (before `state` answered).
    pub provider: String,
    pub model_id: String,
    pub label: String,
    pub local: bool,
    pub managed_local: bool,
    pub horizon_kv: bool,
    pub resident: bool,
    pub system_memory_bytes: Option<u64>,
    /// The session's level; `None` runs the model's default.
    pub thinking: Option<String>,
    pub default_thinking: Option<String>,
    pub levels: Vec<String>,
    pub thinking_settable: bool,
    /// Whether the model takes image attachments; `None` while unknown.
    pub accepts_images: Option<bool>,
    /// Whether audio and video go to the model as files (not frames and a transcript).
    pub accepts_audio: bool,
    pub accepts_video: bool,
}
impl ModelView {
    /// The model `model` reports, labelled from the model list when it is loaded.
    pub fn of(model: &Model) -> Option<Self> {
        let option = |provider: &str, id: &str| {
            model
                .models
                .iter()
                .find(|m| m.provider == provider && m.model_id == id)
        };
        let label = |provider: &str, id: &str| {
            option(provider, id)
                .map_or_else(|| crate::model::display_model_name(id), |m| m.label.clone())
        };
        // The model list knows every model; `ready` only the one the engine started with.
        let started_with = match model.connection() {
            Connection::Live { model: id, .. } => Some(id.as_str()),
            _ => None,
        };
        let accepts_images = |provider: &str, id: &str| {
            option(provider, id)
                .and_then(|m| m.vision)
                .or_else(|| model.ready_image_input.filter(|_| started_with == Some(id)))
        };
        // The engine's report covers the route as well as the model; it wins over catalog rows.
        let media = |id: &str| {
            model
                .media_input
                .as_ref()
                .filter(|(reported, _)| reported == id)
                .map(|(_, input)| *input)
                .unwrap_or_default()
        };
        if let Some(current) = &model.current_model {
            let native = media(&current.model_id);
            return Some(Self {
                label: label(&current.provider, &current.model_id),
                provider: current.provider.clone(),
                model_id: current.model_id.clone(),
                local: current.local,
                managed_local: current.managed_local,
                horizon_kv: current.horizon_kv,
                resident: current.resident,
                system_memory_bytes: current.system_memory_bytes,
                thinking: current.thinking.clone(),
                default_thinking: current.default_thinking.clone(),
                levels: current.levels.clone(),
                thinking_settable: current.thinking_settable,
                accepts_images: accepts_images(&current.provider, &current.model_id),
                accepts_audio: native.audio,
                accepts_video: native.video,
            });
        }
        match model.connection() {
            Connection::Live { model: id, .. } => Some(Self {
                provider: String::new(),
                model_id: id.clone(),
                label: crate::model::display_model_name(id),
                local: false,
                managed_local: false,
                horizon_kv: false,
                resident: false,
                system_memory_bytes: None,
                thinking: None,
                default_thinking: None,
                levels: Vec::new(),
                thinking_settable: false,
                accepts_images: model.ready_image_input,
                accepts_audio: media(id).audio,
                accepts_video: media(id).video,
            }),
            _ => None,
        }
    }
}

/// Everything the UI shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub platform: &'static str,
    pub apple_silicon: bool,
    /// `None` until the user picks a folder; the UI then shows the welcome screen.
    pub workspace: Option<Workspace>,
    pub connection: ConnectionView,
    /// Identifies the running engine tab independently of the selected conversation.
    pub engine_id: Option<u64>,
    pub title: String,
    pub model: Option<ModelView>,
    /// Switchable models belonging to this worker, shared across unchanged snapshots.
    pub models: Arc<Vec<ModelOption>>,
    /// The selected worker's settings page, absent before loading or while opening a session.
    pub settings_page: Option<Arc<SettingsView>>,
    /// Approval mode in force: `readonly`, `ask`, `write` or `auto`.
    pub approval: Option<String>,
    pub session_id: Option<String>,
    pub collab_session_id: Option<String>,
    /// The project's Companion catalog, even when a regular chat is on screen.
    pub(crate) collab_chats: Option<crate::app::collab::chats::Catalog>,
    /// Sessions Companion started for itself (research, delegated work, earlier Companion chats).
    /// They live inside the Companion chat, not in the chat list.
    pub collab_sessions: Vec<String>,
    /// Populated only when the active session on screen is the project's Companion chat.
    pub(crate) collab_mind: Option<crate::app::collab::session::MindView>,
    /// Binds pre-handshake input to the conversation this engine actually opened.
    pub startup_draft_key: Option<String>,
    pub history_loading: bool,
    /// Whether to expand reasoning by default, from this engine's effective UI settings.
    pub show_thinking: bool,
    pub turn_running: bool,
    pub turn_started_at_ms: Option<u64>,
    pub waiting_for_background: bool,
    /// Names of the background jobs that wait is for.
    pub waiting_jobs: Vec<String>,
    pub compacting: bool,
    pub background_compacting: bool,
    pub model_progress: Option<crate::model::ModelProgress>,
    pub extension_progress: Option<crate::model::ExtensionProgress>,
    pub runtime_progress: Option<crate::model::RuntimeProgress>,
    pub last_inference: Option<crate::model::ModelProgress>,
    pub turn_output_tokens: Option<u64>,
    pub loading_local_model: Option<String>,
    /// Changes made but not applied yet, usually because a turn is running.
    pub pending_changes: Option<crate::tabs::PendingChanges>,
    pub local_load_failure: Option<crate::tabs::LocalLoadFailure>,
    pub can_send: bool,
    pub sessions: Vec<SessionView>,
    /// Shared with the previous snapshot where unchanged (see [`EntryViews`]).
    pub entries: Vec<Arc<EntryView>>,
    pub(crate) turn_files: HashMap<usize, crate::model::TurnFiles>,
    pub approvals: Vec<ApprovalView>,
    /// The open question, if the agent is waiting for an answer.
    pub question: Option<QuestionView>,
    pub plan: Vec<TaskView>,
    pub changes: Vec<ChangeView>,
    pub stats: StatsView,
    pub session_review: Option<Value>,
    /// How full the model's context is, once the engine reported it.
    pub context: Option<ContextView>,
    pub voice: VoiceView,
}

/// Hands-free voice mode as the panel shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceView {
    pub phase: crate::voice::Phase,
    pub muted: bool,
    pub spoken_replies: bool,
    pub heard: Option<String>,
    pub problem: Option<String>,
    pub accepted_images: Vec<String>,
    pub hearing_id: Option<u64>,
    pub speech_preview: Option<String>,
    pub held_token: Option<String>,
    pub push_to_talk: bool,
    pub utterance_images: bool,
    /// The microphone level, 0 to 100.
    pub level: u8,
    /// An utterance is being heard.
    pub hearing: bool,
    /// Something is being read aloud.
    pub reading: bool,
    /// The session microphone is open: speech is heard at any time, including during a turn
    /// or a reply.
    pub listening: bool,
    pub mic_pending: Option<crate::voice::MicPending>,
    pub mic_attempt: Option<u64>,
    pub source: Option<String>,
    pub wake_word: bool,
    pub wake_enabled: bool,
    pub wake_active: bool,
    pub wake_preview: Option<String>,
    pub companion_wake: Option<&'static str>,
    /// What the user said that waits, in order, to be sent once Dial is free.
    pub queued: Vec<String>,
}

/// The conversation's size against the model's context window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextView {
    pub tokens: u64,
    /// Effective window, or catalog capacity on engines without that field.
    pub window: Option<u64>,
    /// Actual loaded window reported by a local server, when known.
    pub loaded_window: Option<u64>,
    /// User/config requested window before capping, when known.
    pub requested_window: Option<u64>,
    pub estimated: bool,
}
impl Snapshot {
    /// The view of `model` at time `now` (Unix seconds, for relative session times).
    pub fn new(model: &Model, workspace: Option<&Workspace>, now: i64) -> Self {
        Self::reusing(model, workspace, now, &mut EntryViews::default())
    }

    /// [`Snapshot::new`], reusing the rows in `views` whose entries did not change.
    pub fn reusing(
        model: &Model,
        workspace: Option<&Workspace>,
        now: i64,
        views: &mut EntryViews,
    ) -> Self {
        Self::building(model, workspace, now, Some(views))
    }

    /// Build metadata without projecting the outgoing transcript during a session switch.
    pub(crate) fn without_transcript(
        model: &Model,
        workspace: Option<&Workspace>,
        now: i64,
    ) -> Self {
        Self::building(model, workspace, now, None)
    }

    fn building(
        model: &Model,
        workspace: Option<&Workspace>,
        now: i64,
        views: Option<&mut EntryViews>,
    ) -> Self {
        let no_workspace = Workspace::new("", None);
        let shown = workspace.unwrap_or(&no_workspace);
        let conversation = &model.conversation;
        let session_id = conversation.session_id().map(str::to_owned);
        let mut seen = HashSet::new();
        let sessions = model
            .sessions
            .iter()
            .filter(|s| seen.insert(s.id.as_str()))
            .map(|s| {
                let mut meta = time::label(&s.updated, now);
                if s.messages > 0 {
                    meta = if meta.is_empty() {
                        format!("{} messages", s.messages)
                    } else {
                        format!("{meta} · {} messages", s.messages)
                    };
                }
                if s.open_elsewhere {
                    meta = if meta.is_empty() {
                        "Open in another Dial process".to_owned()
                    } else {
                        format!("{meta} · open in another Dial process")
                    };
                }
                SessionView {
                    id: s.id.clone(),
                    title: s.title.clone(),
                    meta,
                    last_message: s.last_message.clone(),
                    empty: s.messages == 0,
                    open_elsewhere: s.open_elsewhere,
                    pinned: s.pinned,
                    selected: session_id.as_deref() == Some(s.id.as_str()),
                    running: false,
                    waiting: false,
                    activity: None,
                }
            })
            .collect();
        let include_transcript = views.is_some();
        let entries = views.map_or_else(Vec::new, |views| views.build(model, shown));
        let approvals = conversation
            .pending_approvals()
            .iter()
            .map(|p| ApprovalView {
                approval_id: p.request.approval_id.clone(),
                tool: p.request.tool.clone(),
                summary: p.request.summary.clone(),
                preview: model.approval_previews.get(&p.request.approval_id).cloned(),
                operation: model
                    .approval_operations
                    .get(&p.request.approval_id)
                    .cloned(),
            })
            .collect();
        let plan = conversation
            .todo()
            .iter()
            .map(|task| TaskView {
                text: task["content"]
                    .as_str()
                    .or_else(|| task["title"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                status: task["status"].as_str().unwrap_or("pending").to_owned(),
            })
            .collect();
        let changed_paths = if include_transcript {
            model.changed_paths()
        } else {
            Vec::new()
        };
        let changes = changed_paths
            .into_iter()
            .map(|(path, revision)| {
                let shown = shown.relative(&path);
                let (dir, name) = match shown.rfind(['/', '\\']) {
                    Some(i) => (&shown[..=i], &shown[i + 1..]),
                    None => ("", shown),
                };
                ChangeView {
                    dir: dir.to_owned(),
                    name: name.to_owned(),
                    revision,
                    path: path.clone(),
                }
            })
            .collect();
        let stats = if include_transcript {
            model.tool_stats()
        } else {
            Default::default()
        };
        Self {
            platform: std::env::consts::OS,
            apple_silicon: crate::app_runner::runtime::host_is_apple_silicon(),
            workspace: workspace.cloned(),
            connection: model.connection().into(),
            engine_id: None,
            model: ModelView::of(model),
            models: Arc::clone(&model.models),
            settings_page: if workspace.is_some() && !model.recovering {
                model.settings_view.clone()
            } else {
                None
            },
            approval: model.approval.clone(),
            title: model.title(),
            session_id,
            collab_session_id: None,
            collab_chats: None,
            collab_sessions: Vec::new(),
            collab_mind: None,
            startup_draft_key: None,
            history_loading: model.history_loading(),
            show_thinking: model
                .settings
                .as_ref()
                .and_then(|settings| settings.get("ui.show_thinking"))
                .and_then(|setting| setting.value.as_bool())
                .unwrap_or(true),
            turn_running: conversation.turn_running(),
            turn_started_at_ms: conversation.turn_started_at_ms(),
            waiting_for_background: conversation.waiting_for_background(),
            waiting_jobs: conversation.waiting_jobs().to_vec(),
            compacting: model.compacting,
            background_compacting: model.background_compacting,
            model_progress: model.model_progress,
            extension_progress: model.extension_progress.clone(),
            runtime_progress: model.runtime_progress.clone(),
            last_inference: model.last_inference,
            turn_output_tokens: model.turn_output_tokens,
            loading_local_model: None,
            pending_changes: None,
            local_load_failure: None,
            can_send: model.can_send(),
            sessions,
            entries,
            turn_files: if include_transcript {
                model.turn_files.clone()
            } else {
                HashMap::new()
            },
            approvals,
            question: conversation.question().map(|request| {
                let mut view = question_view(request);
                view.operation = model.question_operation.clone();
                view
            }),
            plan,
            changes,
            stats: StatsView {
                running: stats.running,
                succeeded: stats.succeeded,
                failed: stats.failed,
            },
            session_review: model.session_review.clone(),
            context: model.context.map(|usage| ContextView {
                tokens: usage.tokens,
                window: model.context_window(),
                loaded_window: model.loaded_context_window(),
                requested_window: model.requested_context_window(),
                estimated: usage.estimated,
            }),
            voice: VoiceView {
                phase: model.voice.phase,
                muted: model.voice.muted,
                spoken_replies: model.spoken_replies(),
                heard: model.voice.heard.clone(),
                problem: model.voice.problem.clone(),
                accepted_images: model.accepted_voice_images.clone(),
                hearing_id: model.voice.hearing_id(),
                speech_preview: model.voice.speech_preview.clone(),
                held_token: model.voice.held_token.clone(),
                push_to_talk: model.voice.push_to_talk,
                utterance_images: model.live_utterance_images_supported,
                level: model.voice.level,
                hearing: model.voice.hearing,
                reading: model.voice.reading,
                listening: model.voice.listening,
                mic_pending: model.voice.mic_pending,
                mic_attempt: model.voice.mic_attempt,
                source: model.voice.source.clone(),
                wake_word: model.voice.wake_word,
                wake_enabled: false,
                wake_active: model.voice.wake_active,
                wake_preview: model.voice.wake_preview().map(str::to_owned),
                companion_wake: None,
                queued: model.voice.queued.clone(),
            },
        }
    }

    /// Keep the selected session and busy background sessions reachable before history arrives.
    pub fn show_activity(&mut self, activity: &HashMap<String, Activity>) {
        for session in &mut self.sessions {
            if let Some(a) = activity.get(&session.id) {
                session.open_elsewhere = false; // Owned by a tab in this window.
                session.running = a.running();
                session.waiting = a.waiting();
                session.activity = Some(a.state);
            }
        }
        let mut missing: Vec<(&String, &Activity)> = activity
            .iter()
            .filter(|(id, a)| {
                let selected = self.session_id.as_ref() == Some(*id) && !self.history_loading;
                (selected || a.running()) && !self.sessions.iter().any(|s| &s.id == *id)
            })
            .collect();
        missing.sort_by(|a, b| a.0.cmp(b.0));
        for (id, a) in missing.into_iter().rev() {
            self.sessions.insert(
                0,
                SessionView {
                    id: id.clone(),
                    title: a.title.clone(),
                    meta: if a.waiting() {
                        "Waiting for you"
                    } else if a.running() {
                        "Running"
                    } else {
                        "Just now"
                    }
                    .into(),
                    last_message: String::new(),
                    pinned: false,
                    open_elsewhere: false,
                    empty: !a.running() && self.entries.is_empty(),
                    selected: self.session_id.as_deref() == Some(id.as_str()),
                    running: a.running(),
                    waiting: a.waiting(),
                    activity: Some(a.state),
                },
            );
        }
    }
}

/// The `snapshot` event: the whole snapshot the first time, then only what changed since the
/// previous one. While a reply streams the transcript is republished about once a frame, and
/// sending all of it each time made long sessions slower the longer they got.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotEvent {
    /// This snapshot's number; published snapshots are numbered 1, 2, 3, …
    pub seq: u64,
    /// The snapshot `patch` applies to (`seq - 1`).
    pub base: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full: Option<Snapshot>,
    /// Changed top-level fields under their camelCase names. For entries, `entriesFrom` and
    /// `entriesTail` replace a suffix; `entriesUpdates` replaces individual `[index, entry]`
    /// pairs in the retained prefix, so changing an old row needn't resend everything after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<serde_json::Map<String, Value>>,
}

/// The latest published snapshot with its number, as the UI asks for it on start or when it
/// missed an event.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SnapshotAt {
    pub seq: u64,
    pub snapshot: Snapshot,
}

/// The last snapshot sent to the UI, to send only what changes next.
#[derive(Debug, Default)]
pub struct Published {
    seq: u64,
    last: Option<Snapshot>,
}

impl Published {
    /// The event that brings the UI to `next`, or `None` when nothing changed.
    pub fn advance(&mut self, next: Snapshot) -> Option<SnapshotEvent> {
        let (full, patch) = match &self.last {
            Some(prev) => {
                let patch = patch(prev, &next);
                if patch.is_empty() {
                    return None;
                }
                (None, Some(patch))
            }
            None => (Some(next.clone()), None),
        };
        self.seq += 1;
        self.last = Some(next);
        Some(SnapshotEvent {
            seq: self.seq,
            base: self.seq - 1,
            full,
            patch,
        })
    }

    /// The last published snapshot; `fresh` is published first when there is none yet.
    pub fn current(&mut self, fresh: impl FnOnce() -> Snapshot) -> SnapshotAt {
        if self.last.is_none() {
            self.advance(fresh());
        }
        SnapshotAt {
            seq: self.seq,
            snapshot: self.last.clone().expect("published above"),
        }
    }
}

/// The rows of the last snapshot with the entries they were made from.
///
/// Reuse a row when its entry, provenance and workspace are unchanged. This keeps
/// a streaming frame from rebuilding every tool row (and copying its output) on each publish.
#[derive(Default)]
pub struct EntryViews {
    workspace: Option<Workspace>,
    rows: Vec<(Entry, Arc<EntryView>)>,
    received_from: HashMap<usize, (String, bool)>,
    voice_prompts: HashSet<usize>,
}

impl EntryViews {
    /// The rows for `entries`, rebuilding only the ones that changed.
    pub(crate) fn build(&mut self, model: &Model, workspace: &Workspace) -> Vec<Arc<EntryView>> {
        let entries = model.conversation.entries();
        if self.workspace.as_ref() != Some(workspace) {
            self.workspace = Some(workspace.clone());
            self.rows.clear();
        }
        self.rows.truncate(entries.len());
        // Provenance rarely changes. Don't hash a row index per historical entry on
        // every streaming frame; only compare individual rows when a collection changed.
        let same_senders = self.received_from == model.received_from;
        let same_voice = self.voice_prompts == model.voice_prompts;
        for (index, entry) in entries.iter().enumerate() {
            if self
                .rows
                .get(index)
                .is_some_and(|(cached, _)| cached == entry)
                && (same_senders
                    || self.received_from.get(&index) == model.received_from.get(&index))
                && (same_voice
                    || self.voice_prompts.contains(&index) == model.voice_prompts.contains(&index))
            {
                continue;
            }
            let row = (
                entry.clone(),
                Arc::new(entry_view(index, entry, workspace, model)),
            );
            match self.rows.get_mut(index) {
                Some(old) => *old = row,
                None => self.rows.push(row),
            }
        }
        if !same_senders {
            self.received_from.clone_from(&model.received_from);
        }
        if !same_voice {
            self.voice_prompts.clone_from(&model.voice_prompts);
        }
        self.rows.iter().map(|(_, view)| Arc::clone(view)).collect()
    }
}

fn entry_view(index: usize, entry: &Entry, workspace: &Workspace, model: &Model) -> EntryView {
    let sender = model
        .received_from
        .get(&index)
        .map(|(from, journal)| (from.as_str(), *journal));
    match entry {
        Entry::User(user) if let Some((sender, _)) = sender => EntryView::Received {
            sender: sender.to_owned(),
            text: user.text.clone(),
            source: ReceivedSource::Journal,
        },
        Entry::User(user) => EntryView::User {
            text: user.text.clone(),
            images: user.images,
            identity_name: user.identity_name.clone(),
            voice: model.voice_prompts.contains(&index),
        },
        Entry::Assistant(answer) => EntryView::Assistant {
            text: answer.text.clone(),
            reasoning: answer.reasoning.trim().to_owned(),
            streaming: answer.streaming,
            abandoned: answer.abandoned,
            speech_queued: answer.speech_queued,
        },
        Entry::Tool(tool) => EntryView::Tool(Box::new(ToolView::new(index, tool, workspace))),
        Entry::Notice(notice) if let Some((sender, from_journal)) = sender => EntryView::Received {
            sender: sender.to_owned(),
            text: notice.message.clone(),
            source: if from_journal {
                ReceivedSource::Journal
            } else {
                ReceivedSource::Live
            },
        },
        Entry::Notice(notice)
            if notice.kind.is_none()
                && notice.lane.is_none()
                && let Some((sender, source)) = notice_sender(&notice.message) =>
        {
            EntryView::Received {
                sender: sender.to_owned(),
                text: notice.message.clone(),
                source,
            }
        }
        Entry::Notice(notice) => EntryView::Notice {
            message: notice.message.clone(),
            lane: notice.lane.clone(),
            notice_kind: notice.kind.clone(),
            speech_queued: notice.speech_queued,
        },
        Entry::Error(message) => EntryView::Error {
            message: message.clone(),
        },
    }
}

/// Older engines send only a preview. Match their two controller notice envelopes,
/// never user/assistant text, typed alerts, or tool output.
fn notice_sender(message: &str) -> Option<(&str, ReceivedSource)> {
    let (sender, source) = if let Some(worker) = message.strip_prefix("Message from ") {
        (
            worker.split_once(" to parent: ")?.0,
            ReceivedSource::WorkerNotice,
        )
    } else {
        (
            message
                .strip_prefix("Project peer ")?
                .strip_suffix(" sent a coordination message.")?,
            ReceivedSource::PeerNotice,
        )
    };
    (!sender.trim().is_empty() && !sender.contains(['\r', '\n'])).then_some((sender, source))
}

/// The fields of `next` that differ from `prev` (see [`SnapshotEvent::patch`]).
pub fn patch(prev: &Snapshot, next: &Snapshot) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    let mut put = |key: &str, value: Value| {
        out.insert(key.to_owned(), value);
    };
    // Destructured so a new field cannot be forgotten here.
    let Snapshot {
        platform,
        apple_silicon,
        workspace,
        connection,
        engine_id,
        title,
        model,
        models,
        settings_page,
        approval,
        session_id,
        collab_session_id,
        collab_chats,
        collab_sessions,
        collab_mind,
        startup_draft_key,
        history_loading,
        show_thinking,
        turn_running,
        turn_started_at_ms,
        waiting_for_background,
        waiting_jobs,
        compacting,
        background_compacting,
        model_progress,
        extension_progress,
        runtime_progress,
        last_inference,
        turn_output_tokens,
        loading_local_model,
        pending_changes,
        local_load_failure,
        can_send,
        sessions,
        entries,
        turn_files,
        approvals,
        question,
        plan,
        changes,
        stats,
        session_review,
        context,
        voice,
    } = next;
    macro_rules! field {
        ($name:ident, $key:literal) => {
            if &prev.$name != $name {
                put($key, serde_json::to_value($name).unwrap_or(Value::Null));
            }
        };
    }
    field!(platform, "platform");
    field!(apple_silicon, "appleSilicon");
    field!(workspace, "workspace");
    field!(connection, "connection");
    field!(engine_id, "engineId");
    field!(title, "title");
    field!(model, "model");
    if !Arc::ptr_eq(&prev.models, models) {
        field!(models, "models");
    }
    if !matches!((&prev.settings_page, settings_page), (Some(old), Some(new)) if Arc::ptr_eq(old, new))
    {
        field!(settings_page, "settingsPage");
    }
    field!(approval, "approval");
    field!(session_id, "sessionId");
    field!(collab_session_id, "collabSessionId");
    field!(collab_chats, "collabChats");
    field!(collab_sessions, "collabSessions");
    field!(collab_mind, "collabMind");
    field!(startup_draft_key, "startupDraftKey");
    field!(history_loading, "historyLoading");
    field!(show_thinking, "showThinking");
    field!(turn_running, "turnRunning");
    field!(turn_started_at_ms, "turnStartedAtMs");
    field!(waiting_for_background, "waitingForBackground");
    field!(waiting_jobs, "waitingJobs");
    field!(compacting, "compacting");
    field!(background_compacting, "backgroundCompacting");
    field!(model_progress, "modelProgress");
    field!(extension_progress, "extensionProgress");
    field!(runtime_progress, "runtimeProgress");
    field!(last_inference, "lastInference");
    field!(turn_output_tokens, "turnOutputTokens");
    field!(loading_local_model, "loadingLocalModel");
    field!(pending_changes, "pendingChanges");
    field!(local_load_failure, "localLoadFailure");
    field!(can_send, "canSend");
    field!(sessions, "sessions");
    field!(turn_files, "turnFiles");
    field!(approvals, "approvals");
    field!(question, "question");
    field!(plan, "plan");
    field!(changes, "changes");
    field!(stats, "stats");
    field!(session_review, "sessionReview");
    field!(context, "context");
    field!(voice, "voice");
    let shared = prev.entries.len().min(entries.len());
    let same = prev.entries[..shared]
        .iter()
        .zip(&entries[..shared])
        .take_while(|(a, b)| Arc::ptr_eq(a, b) || a == b)
        .count();
    // Keep suffix patches for appends, truncations and dense changes. For sparse edits, send
    // only the changed rows in the overlap, plus the usual suffix patch if the length changes.
    let mut tail = same;
    if same < shared && prev.session_id == next.session_id {
        let limit = (shared - same) / 2;
        let updates: Vec<_> = (same..shared)
            .filter(|&i| {
                !Arc::ptr_eq(&prev.entries[i], &entries[i]) && prev.entries[i] != entries[i]
            })
            .take(limit + 1)
            .map(|i| (i, &entries[i]))
            .collect();
        if updates.len() <= limit {
            put("entriesUpdates", serde_json::to_value(updates).unwrap());
            tail = shared;
        }
    }
    if tail < prev.entries.len() || tail < entries.len() {
        put("entriesFrom", tail.into());
        put(
            "entriesTail",
            serde_json::to_value(&entries[tail..]).unwrap_or(Value::Null),
        );
    }
    out
}

/// The UI's view of a `question` request. A request without its identity or questions still
/// shows its text, with an empty `id` so it is not offered for answering.
fn question_view(request: &Value) -> QuestionView {
    let text = |value: &Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let items: Vec<QuestionItemView> = request["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|q| {
            let options = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| {
                    Some(QuestionOptionView {
                        label: text(&o["label"])?,
                        description: text(&o["description"]),
                        preview: text(&o["preview"]),
                    })
                })
                .collect::<Vec<_>>();
            Some(QuestionItemView {
                id: text(&q["id"])?,
                header: text(&q["header"]),
                text: text(&q["question"])?,
                multi: q["multi"].as_bool().unwrap_or_default(),
                recommended: q["recommended"]
                    .as_u64()
                    .map(|i| i as usize)
                    .filter(|&i| i < options.len()),
                options,
            })
        })
        .collect();
    let id = request["question_id"].as_str().unwrap_or_default();
    if !items.is_empty() && QuestionRef::of(request).is_some() {
        return QuestionView {
            id: id.to_owned(),
            items,
            operation: None,
        };
    }
    QuestionView {
        id: String::new(),
        items: vec![QuestionItemView {
            id: String::new(),
            header: None,
            text: text(&request["question"])
                .or_else(|| items.first().map(|item| item.text.clone()))
                .unwrap_or_else(|| "Dial is asking a question.".to_owned()),
            options: Vec::new(),
            multi: false,
            recommended: None,
        }],
        operation: None,
    }
}
