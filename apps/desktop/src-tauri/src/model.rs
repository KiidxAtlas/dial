//! Application state built from engine updates. Pure: no toolkit, no threads.
//!
//! [`Model::apply`] folds one [`Update`] in and returns follow-up [`Command`]s (refreshing the
//! session list, recovering after lost events). The conversation itself is
//! [`dial_client::Conversation`], the shared view model every Dial frontend uses.

use crate::engine::{Command, Purpose, QuestionRef, Update};
use crate::session_preview::recent_messages;
use crate::settings::{self, SettingsView};
use crate::voice::{self, Voice};
use dial_client::{Conversation, Entry, Message, Ready, RequestId};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Legacy unmarked compaction frame prepended by older engines' model-visible `messages()`.
const COMPACTION_FRAME: &str =
    "<summary>\nSummary of the earlier conversation (older messages were compacted away):\n";
const MODEL_DISCOVERY_RETRY: Duration = Duration::from_secs(30);

/// Whether `messages` holds a compacted model view rather than the full active-branch archive.
pub(crate) fn has_compaction_truncation(messages: &[Value]) -> bool {
    messages.iter().any(|message| {
        message["dial_compaction_summary"] == true
            || message["dial_compaction_notes"] == true
            || message["dial_compaction_files"] == true
            || message["dial_compaction_critical"] == true
            || !message["dial_snapcompact"].is_null()
            || (message["dial_structured_text"] != true
                && message["content"]
                    .as_str()
                    .is_some_and(|text| text.starts_with(COMPACTION_FRAME)))
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub(crate) struct TurnFiles {
    paths: Vec<String>,
    incomplete: Option<String>,
    #[serde(default, rename = "lineCounts", alias = "line_counts")]
    line_counts: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    changeset: Option<Value>,
}

fn record_turn_files(
    files: &mut HashMap<usize, TurnFiles>,
    conversation: &Conversation,
    senders: &HashMap<usize, (String, bool)>,
    value: &Value,
    changeset: Option<&Value>,
) {
    if let Ok(mut receipt) = serde_json::from_value::<TurnFiles>(value.clone())
        && let Some(index) = conversation
            .entries()
            .iter()
            .enumerate()
            .rposition(|(i, entry)| matches!(entry, Entry::User(_)) && !senders.contains_key(&i))
    {
        if let Some(cs) = changeset.filter(|v| v.is_object()) {
            receipt.changeset = Some(cs.clone());
        }
        files.insert(index, receipt);
    }
}

/// Project side metadata with the same row order used by load_snapshot and load_history.
fn replay_metadata(
    messages: &[Value],
) -> (HashMap<usize, (String, bool)>, HashMap<usize, TurnFiles>) {
    let mut replay = Conversation::default();
    let mut files = HashMap::new();
    let mut senders = HashMap::new();
    for message in messages {
        if message["role"] == "dial_turn_files" {
            record_turn_files(
                &mut files,
                &replay,
                &senders,
                &message["file_changes"],
                message.get("changeset"),
            );
            continue;
        }
        let index = replay.entries().len();
        let sender = journal_sender(message).map(str::to_owned);
        replay.apply(&Message::Event(dial_client::Event {
            kind: "replay_message".into(),
            body: json!({ "message": message }),
        }));
        if let Some(from) = sender
            && replay.entries().len() == index + 1
        {
            senders.insert(index, (from, true));
        }
    }
    (senders, files)
}

/// Mail is display data, not a prompt. Never classify a person's text by a bracketed prefix.
fn journal_sender(message: &Value) -> Option<&str> {
    if message["role"] != "user" || message["dial_structured_text"] == true {
        return None;
    }
    // The engine writes these records as plain text; preserve other shapes (e.g. attachments).
    let text = message["content"].as_str()?;
    if let Some(sender) = message["dial_worker_result"].as_str() {
        return Some(if sender.trim().is_empty() {
            "worker"
        } else {
            sender
        });
    }
    if message["dial_child_coordination"] != true {
        return None;
    }
    // Coordination also includes restart briefings. Only a mailbox envelope names a sender.
    let sender = text.strip_prefix("[Message from ")?.split_once("]\n")?.0;
    (!sender.trim().is_empty() && !sender.contains(['\r', '\n'])).then_some(sender)
}
#[cfg(test)]
mod tests;

/// State of the engine connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// Launching the engine and negotiating.
    Starting,
    /// Connected and serving.
    Live {
        model: String,
        engine_version: Option<String>,
    },
    /// No engine: the design preview.
    Preview,
    /// The engine could not be started.
    Failed(String),
    /// The engine exited or its output broke.
    Ended,
}

/// One row of the session sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    /// Last activity as the engine reports it (display text).
    pub updated: String,
    pub messages: u64,
    /// The latest request, clipped for the sidebar's hover preview.
    pub last_message: String,
    pub pinned: bool,
    pub current: bool,
    /// Another Dial process holds the journal. Attach there rather than opening a writer.
    pub open_elsewhere: bool,
}

impl SessionSummary {
    /// Parse one `list_sessions` entry; `None` without an id.
    pub fn from_wire(entry: &Value) -> Option<Self> {
        let id = entry["session_id"].as_str().filter(|id| !id.is_empty())?;
        let text = |key: &str| {
            entry[key]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let title = text("title")
            .or_else(|| text("first_message"))
            .unwrap_or_else(|| "Untitled session".to_owned());
        let updated = match entry
            .get("last_conversation_activity")
            .unwrap_or(&entry["updated"])
        {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        Some(Self {
            id: id.to_owned(),
            title: first_line(&title, 80),
            updated,
            messages: entry["messages"].as_u64().unwrap_or_default(),
            last_message: text("last_message")
                .map(|m| first_line(&m, 160))
                .unwrap_or_default(),
            pinned: entry["pinned"].as_bool().unwrap_or_default(),
            current: entry["current"].as_bool().unwrap_or_default(),
            open_elsewhere: entry["open_elsewhere"].as_bool().unwrap_or_default(),
        })
    }
}

/// The first line of `text`, clipped to `max` characters with an ellipsis.
pub fn first_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= max {
        line.to_owned()
    } else {
        let mut clipped: String = line.chars().take(max.saturating_sub(1)).collect();
        clipped.push('…');
        clipped
    }
}

/// `fresh` (the engine's list, newest activity first) with the rows that did not change since
/// `previous` kept in their `previous` order. Opening a session can bump its timestamp in the
/// engine without adding anything to it; without this the clicked row would jump to the top.
/// Rows that are new or gained messages keep the engine's position, so real activity still
/// floats up.
pub fn keep_session_order(
    previous: &[SessionSummary],
    fresh: Vec<SessionSummary>,
) -> Vec<SessionSummary> {
    let before: HashMap<&str, (usize, &SessionSummary)> = previous
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), (i, s)))
        .collect();
    let unchanged = |s: &SessionSummary| {
        before
            .get(s.id.as_str())
            .is_some_and(|(_, old)| old.messages == s.messages)
    };
    let mut kept: Vec<SessionSummary> = fresh.iter().filter(|s| unchanged(s)).cloned().collect();
    kept.sort_by_key(|s| before[s.id.as_str()].0);
    // The sidebar also groups by age. A resume touches the journal but is not a new message.
    for row in &mut kept {
        let old = before[row.id.as_str()].1;
        if !old.updated.is_empty() {
            row.updated.clone_from(&old.updated);
        }
    }
    let mut kept = kept.into_iter();
    fresh
        .into_iter()
        .map(|s| {
            if unchanged(&s) {
                kept.next().unwrap_or(s)
            } else {
                s
            }
        })
        .collect()
}

/// Counts of tool calls by state, for the activity summary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolStats {
    pub running: usize,
    pub succeeded: usize,
    pub failed: usize,
}

/// The model in force and its reasoning controls (`state.current_model`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CurrentModel {
    pub provider: String,
    pub model_id: String,
    /// The effective window from `state`, absent on older engines.
    pub context_window: Option<u64>,
    /// Actual loaded window reported by a local server, when probed.
    pub loaded_context_window: Option<u64>,
    /// User/config requested window before hardware/server capping.
    pub requested_context_window: Option<u64>,
    /// True when the active model runs locally (Dial MLX/GGUF or localhost server).
    pub local: bool,
    /// True when Dial supervises this local server (so it can be unloaded/restarted).
    pub managed_local: bool,
    /// True when experimental HorizonKV NVMe offload is enabled in settings.
    pub horizon_kv: bool,
    /// True while Dial's supervised local server currently holds the model in RAM.
    pub resident: bool,
    /// Machine physical RAM reported by the engine (bytes), when known.
    pub system_memory_bytes: Option<u64>,
    /// The session's reasoning level; `None` runs the model's default.
    pub thinking: Option<String>,
    /// The model's default level, when the catalog knows it.
    pub default_thinking: Option<String>,
    /// Levels `set_thinking` accepts for this model.
    pub levels: Vec<String>,
    pub thinking_settable: bool,
}

impl CurrentModel {
    /// Parse `state.current_model`; `None` without a provider and model id.
    pub fn from_wire(value: &Value) -> Option<Self> {
        let provider = value["provider"].as_str().filter(|s| !s.is_empty())?;
        let model_id = value["model_id"].as_str().filter(|s| !s.is_empty())?;
        let thinking = &value["thinking"];
        Some(Self {
            provider: provider.to_owned(),
            model_id: model_id.to_owned(),
            context_window: value["context_window"].as_u64().filter(|&n| n > 0),
            loaded_context_window: value["loaded_context_window"].as_u64().filter(|&n| n > 0),
            requested_context_window: value["requested_context_window"]
                .as_u64()
                .filter(|&n| n > 0),
            local: value["local"].as_bool().unwrap_or(provider == "mlx"),
            managed_local: value["managed_local"].as_bool().unwrap_or(false),
            horizon_kv: value["horizon_kv"].as_bool().unwrap_or(false),
            resident: value["resident"].as_bool().unwrap_or(false),
            system_memory_bytes: value["system_memory_bytes"].as_u64().filter(|&n| n > 0),
            thinking: thinking["level"].as_str().map(str::to_owned),
            default_thinking: thinking["default_level"].as_str().map(str::to_owned),
            levels: strings(&thinking["levels"]),
            thinking_settable: thinking["settable"].as_bool().unwrap_or_default(),
        })
    }
}

/// A readable name for a model ID or label. Local models are addressed by absolute path; show
/// `org/name` from a Hugging Face cache path (with the quant file for a GGUF), otherwise the
/// file or folder name. Anything that is not an absolute path is returned unchanged. For display
/// only: selection and routing keep the full ID.
pub fn display_model_name(id: &str) -> String {
    let trimmed = id.trim().trim_end_matches(['/', '\\']);
    let bytes = trimmed.as_bytes();
    let absolute = trimmed.starts_with('/')
        || trimmed.starts_with("~/")
        || trimmed.starts_with("\\\\")
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'));
    if !absolute {
        return id.to_owned();
    }
    let parts: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let file = parts.last().copied().unwrap_or(trimmed);
    let stem = file
        .len()
        .checked_sub(5)
        .filter(|&at| file.is_char_boundary(at) && file[at..].eq_ignore_ascii_case(".gguf"))
        .map(|at| &file[..at]);
    match parts.iter().find_map(|part| part.strip_prefix("models--")) {
        Some(repo) => {
            let repo = repo.replace("--", "/");
            stem.map_or(repo.clone(), |stem| format!("{repo} · {stem}"))
        }
        None => stem.unwrap_or(file).to_owned(),
    }
}

/// One model `set_model` accepts (a `list_models` row).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub provider: String,
    pub model_id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
    pub context_window: Option<u64>,
    pub reasoning: bool,
    /// Levels `set_thinking` accepts once this model runs, so a queued model can offer them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub thinking_levels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_thinking: Option<String>,
    #[serde(serialize_with = "serialize_supported")]
    pub vision: Option<bool>,
    /// Native audio and video input, as the catalog or provider declares it.
    #[serde(serialize_with = "serialize_supported")]
    pub audio: Option<bool>,
    #[serde(serialize_with = "serialize_supported")]
    pub video: Option<bool>,
    /// Configured by the user: the main model, a favorite, a profile or a role.
    pub configured: bool,
    /// Saved in `model_favorites`.
    pub favorite: bool,
    /// Discovered in a downloaded local model store.
    pub local: bool,
    /// Present in the provider's live `/models` or account listing.
    pub listed: bool,
    /// Only from the static bundled catalog (not configured, local, or live-listed).
    pub catalog_only: bool,
    pub local_engine: Option<EngineChoice>,
    pub memory_fit: Option<MemoryFit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_readiness: Option<Value>,
}

/// The picker only advertises confirmed capabilities; engine decisions retain the unknown state.
fn serialize_supported<S: serde::Serializer>(
    supported: &Option<bool>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_bool(*supported == Some(true))
}

/// Native audio and video input a route accepts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MediaInput {
    pub audio: bool,
    pub video: bool,
}

impl MediaInput {
    /// `media_input` of a `ready` frame or switch result, tagged with the model it describes.
    pub fn reported(value: &Value, model: &str) -> Option<(String, Self)> {
        let input = value.get("media_input").filter(|v| v.is_object())?;
        Some((
            model.to_owned(),
            Self {
                audio: input["audio"].as_bool() == Some(true),
                video: input["video"].as_bool() == Some(true),
            },
        ))
    }
}

/// Memory-fit estimate reported by the engine for a downloaded local model.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct MemoryFit {
    pub fit: String,
    pub weights_bytes: u64,
    pub kv_bytes: u64,
    pub resident_bytes: u64,
    pub memory_bytes: Option<u64>,
    pub context_tokens: u64,
    pub max_context_tokens: u64,
}

/// Only present when the connected engine supports per-model runtime selection.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct EngineChoice {
    pub selected: String,
    pub choices: Vec<String>,
    pub setting: String,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub installed: std::collections::BTreeMap<String, bool>,
}
impl ModelOption {
    /// Parse one `list_models` row; `None` without a provider and model id.
    pub fn from_wire(value: &Value) -> Option<Self> {
        let provider = value["provider"].as_str().filter(|s| !s.is_empty())?;
        let model_id = value["model_id"].as_str().filter(|s| !s.is_empty())?;
        let sources = strings(&value["sources"]);
        let favorite = sources.iter().any(|source| source == "favorite");
        let configured = sources.iter().any(|source| {
            matches!(source.as_str(), "main" | "favorite")
                || source.starts_with("profile:")
                || source.starts_with("role:")
        });
        let listed = sources.iter().any(|source| source == "listing");
        let catalog_only = !sources.is_empty() && sources.iter().all(|source| source == "catalog");
        Some(Self {
            provider: provider.to_owned(),
            model_id: model_id.to_owned(),
            label: display_model_name(
                value["label"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(model_id),
            ),
            created_at: value["created_at"].as_u64().filter(|date| *date > 0),
            context_window: value["context_window"].as_u64(),
            reasoning: value["reasoning"].as_bool().unwrap_or_default(),
            thinking_levels: strings(&value["thinking_levels"]),
            default_thinking: value["default_thinking"].as_str().map(str::to_owned),
            vision: value["vision"].as_bool(),
            audio: value["audio"].as_bool(),
            video: value["video"].as_bool(),
            configured,
            favorite,
            local: sources.iter().any(|source| source == "local"),
            listed,
            catalog_only,
            local_engine: serde_json::from_value(value["local_engine"].clone()).ok(),
            memory_fit: serde_json::from_value(value["memory_fit"].clone()).ok(),
            role_readiness: value
                .get("role_readiness")
                .filter(|map| map.is_object())
                .cloned(),
        })
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The user's answer to one question of the open `ask` request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    /// The question's `id`.
    pub id: String,
    /// Chosen option labels.
    #[serde(default)]
    pub selected: Vec<String>,
    /// Free text instead of, or besides, an option.
    #[serde(default)]
    pub custom: Option<String>,
    /// Image files attached to the free text, by path (the engine reads and verifies them).
    #[serde(default)]
    pub images: Vec<String>,
    /// Pasted images as base64; the app saves them to files and sends their paths.
    #[serde(default)]
    pub inline_images: Vec<String>,
}

/// How the user closes the open question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    /// Submit the answers.
    Answers,
    /// Decline to answer; the agent carries on without them. Older engines have no skip, so
    /// there this ends the turn.
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalPreview {
    pub session: Option<String>,
    pub project: Option<String>,
    pub unavailable_reason: Option<String>,
    /// What Undo can restore after the call; absent from older engines.
    pub undo: Option<String>,
}

fn approval_preview(frame: &Value) -> Option<(String, ApprovalPreview)> {
    let id = frame["approval_id"].as_str()?.to_owned();
    let preview = serde_json::from_value(frame.get("approval_preview")?.clone()).ok()?;
    Some((id, preview))
}

fn approval_operation(
    frame: &Value,
) -> Option<(String, dial_core::runtime::operation::OperationView)> {
    let id = frame["approval_id"].as_str()?.to_owned();
    let operation = serde_json::from_value(frame.get("operation")?.clone()).ok()?;
    Some((id, operation))
}

fn question_operation(frame: &Value) -> Option<dial_core::runtime::operation::OperationView> {
    serde_json::from_value(frame.get("operation")?.clone()).ok()
}

/// Everything the UI shows that comes from the engine.
#[derive(Debug, Default)]
pub struct Model {
    pub connection: Option<Connection>,
    pub conversation: Conversation,
    pub(crate) approval_previews: HashMap<String, ApprovalPreview>,
    pub(crate) approval_operations: HashMap<String, dial_core::runtime::operation::OperationView>,
    pub(crate) question_operation: Option<dial_core::runtime::operation::OperationView>,
    /// Senders of delivery notices and controller-authored journal records, with whether the
    /// record came from the session journal (`true`) or a live arrival notice (`false`).
    /// The wire client retains the text but not its provenance. Index only rows it actually appended.
    pub(crate) received_from: HashMap<usize, (String, bool)>,
    pub(crate) turn_files: HashMap<usize, TurnFiles>,
    pub sessions: Vec<SessionSummary>,
    /// Ignore late pages from a history refresh superseded by a new one.
    session_page: Option<(RequestId, u64)>,
    session_pages: Vec<SessionSummary>,
    /// Only complete, modern lists support local edits and a single-row move.
    session_cache_ready: bool,
    session_pages_cacheable: bool,
    session_turn_refresh: Option<String>,
    /// Local writer locks, keyed by journal and retiring tab, that a list can report as external.
    retiring_sessions: HashMap<String, u64>,
    /// Confirmed deletions: outstanding list pages (including other tabs') may predate them.
    pub(crate) deleted: HashSet<String>,
    /// The model in force, once the engine reported it.
    pub current_model: Option<CurrentModel>,
    /// The approval mode in force (`ask`, `write`, `auto`, `readonly`).
    pub approval: Option<String>,
    /// Models the user can switch to, once loaded.
    pub models: Arc<Vec<ModelOption>>,
    last_discovery: Option<Instant>,
    discovery_retry_at: Option<Instant>,
    discovering: bool,
    /// Short-lived message for the toast area (a refused request, a failed approval).
    pub toast: Option<String>,
    /// Whether the model the engine started with takes images (`ready.image_input`).
    pub ready_image_input: Option<bool>,
    /// Native media the engine's active route accepts, and the model id it was reported for
    /// (`ready.media_input` or a model switch result); `None` from an engine without native media.
    pub media_input: Option<(String, MediaInput)>,
    /// Whether the engine takes the structured `type_context` on `send` (`ready.features`).
    pub type_context_supported: bool,
    /// Whether the engine accepts transient `client_context` on `send` (`ready.features`).
    pub client_context_supported: bool,
    /// Whether the engine accepts `identity_context` on `send`/`retry`/`live_listen` (`ready.features`).
    pub identity_context_supported: bool,
    pub companion_notice_supported: bool,
    pub companion_ack_supported: bool,
    /// This engine handles typed playback and speech-tool access using the speaker toggle.
    pub spoken_replies_supported: bool,
    pub send_no_tools_supported: bool,
    question_skip_supported: bool,
    /// User rows originating from tool-enabled requests in this worker. Replayed
    /// history has no such authority to execute Companion action envelopes.
    action_prompts: HashSet<usize>,
    /// Session microphone prompts. History does not carry input provenance.
    pub(crate) voice_prompts: HashSet<usize>,
    pub live_images_supported: bool,
    pub live_utterance_images_supported: bool,
    pub live_identity_supported: bool,
    pub live_identity_address_supported: bool,
    pub live_wake_word_supported: bool,
    pub live_mic_control_supported: bool,
    pub live_wake_routes_supported: bool,
    /// Image IDs acknowledged by accepted voice transcripts, including after a late stop.
    pub accepted_voice_images: Vec<String>,
    /// Automatic speech is opt-in and bound to this model's current chat, not to the mic.
    spoken_reply_sessions: HashSet<String>,
    /// Whether a model switch can ask the engine to start its own local inference server.
    pub prepare_local_model_supported: bool,
    /// The settings reference (`settings_schema`'s `settings`), once loaded.
    pub settings_schema: Option<Vec<Value>>,
    /// Saved settings' effective values by key, once loaded.
    pub settings: Option<HashMap<String, SavedSetting>>,
    /// Derived once per settings response, shared by snapshots and native settings readers.
    pub settings_view: Option<Arc<SettingsView>>,
    settings_saved_revision: u64,
    /// Models that generate images (`list_models` rows with `purpose: "image"`), once asked; empty
    /// when the engine predates that listing.
    pub image_models: Option<Vec<Value>>,
    pending: HashMap<RequestId, Purpose>,
    /// User-visible guidance awaiting engine acknowledgement, without legacy Type framing.
    pending_notes: HashMap<RequestId, String>,
    pub(crate) recovering: bool,
    /// A terminal recovery failure must not start another request for the same gap.
    recovery_failed: bool,
    /// In-flight `messages_page` fetch for full uncompacted archived history (or oversized recovery).
    history_page: Option<(RequestId, u64)>,
    history_pages: Vec<Value>,
    history_page_session: Option<String>,
    history_page_from_truncation: bool,
    history_page_live: Option<Value>,
    /// Sessions to delete once the engine has moved off them (it refuses the active one).
    delete_after_switch: Vec<String>,
    /// Saved settings wait for the running turn to end before they are applied.
    apply_pending: bool,
    /// `apply_settings` has been queued or sent to the engine and has not settled yet.
    applying_settings: bool,
    /// The conversation's size in tokens as the engine last reported it (`context_usage`).
    pub context: Option<ContextUsage>,
    pub session_review: Option<Value>,
    /// Latest telemetry for the active inference request, never conversation history.
    pub model_progress: Option<ModelProgress>,
    pub compacting: bool,
    pub background_compacting: bool,
    /// Latest safe phase from this engine's single extension job.
    pub extension_progress: Option<ExtensionProgress>,
    /// Scoped by the caller's per-apply identifier, not retained in transcript history.
    pub runtime_progress: Option<RuntimeProgress>,
    /// Merged telemetry from the latest turn/step (decode tok/s, prompt cache hits), retained
    /// briefly after `model_progress` clears so local users can see speed and cache efficiency.
    pub last_inference: Option<ModelProgress>,
    /// Output tokens reported since the latest prompt, across every model call that answered it.
    pub turn_output_tokens: Option<u64>,
    /// Hands-free voice mode.
    pub voice: Voice,
    /// Whether the engine reads saved sessions without opening them (`session_messages`).
    pub session_messages_supported: bool,
    pub rename_session_supported: bool,
    /// Budgeted recent records from saved conversations, drained by the preview cache.
    pub read_sessions: Vec<(String, Vec<Value>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RuntimeProgress {
    id: u64,
    phase: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExtensionProgress {
    revision: u64,
    phase: String,
}

impl ExtensionProgress {
    // Extension logs include commands, paths and arbitrary subprocess output. Only publish
    // known phases and validated download counters from the managed runtime installer.
    pub(crate) fn phase(line: &str) -> Option<&str> {
        Some(match line {
            "archive verified (sha256 ok)" => "Unpacking runtime…",
            "Verifying archive checksum…" => "Verifying runtime…",
            _ if line.starts_with("Archive verified (SHA-256).") => "Unpacking runtime…",
            "checking that it works" => "Checking runtime…",
            "starting the server to check it (first run downloads packages)" => "Checking server…",
            "Key accepted and saved." => "Loading server settings…",
            _ if line.contains("is not on PATH; installing Dial's managed") => {
                "Installing runtime…"
            }
            _ if line.starts_with("downloading ") => "Downloading runtime…",
            _ if line.starts_with("health check passed with ") => "Saving server…",
            _ if crate::updates::archive_counter(line) => line,
            _ => return None,
        })
    }

    fn next(previous: Option<&Self>, line: &str) -> Option<Self> {
        let phase = Self::phase(line)?;
        Some(Self {
            revision: previous.map_or(1, |p| p.revision.wrapping_add(1)),
            phase: phase.to_owned(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, serde::Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct ModelProgress {
    pub phase: InferencePhase,
    pub processed_tokens: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    #[serde(default)]
    pub tokens_per_second: Option<f64>,
    pub rate_source: Option<RateSource>,
    pub first_output_ms: Option<u64>,
    pub load_secs: Option<f64>,
    pub request_secs: Option<f64>,
    pub prefill_tokens_per_second: Option<f64>,
    pub request_tokens_per_second: Option<f64>,
    #[serde(default)]
    pub cached_tokens: Option<u64>,
    #[serde(default)]
    pub eta_secs: Option<f64>,
    #[serde(default)]
    pub estimated: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RateSource {
    Native,
    Observed,
    Estimated,
    Request,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InferencePhase {
    Loading,
    Processing,
    Generating,
}

/// How much of the model's context the conversation fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextUsage {
    pub tokens: u64,
    /// Counted roughly rather than by the provider.
    pub estimated: bool,
}

pub use dial_client::state::settings_tree::SavedSetting;

impl Model {
    /// A model waiting for its engine.
    pub fn starting() -> Self {
        Self {
            connection: Some(Connection::Starting),
            ..Self::default()
        }
    }

    /// A model for the design preview, with no engine behind it.
    pub fn preview() -> Self {
        Self {
            connection: Some(Connection::Preview),
            ..Self::default()
        }
    }

    fn rebuild_settings_view(&mut self) {
        self.settings_view = self
            .settings_schema
            .as_deref()
            .zip(self.settings.as_ref())
            .map(|(schema, saved)| {
                let mut view = settings::view(schema, saved);
                view.saved_revision = self.settings_saved_revision;
                if let Some(rows) = &self.image_models {
                    settings::offer_image_models(&mut view, rows);
                }
                Arc::new(view)
            });
    }

    fn turn_refresh(&self, result: &Value) -> Command {
        if self.session_cache_ready
            && let Some(id) = result["session_id"].as_str()
            && Some(id) == self.conversation.session_id()
            && self.sessions.iter().any(|s| s.current && s.id == id)
        {
            return Command::ListSessionsAfterTurn(id.to_owned());
        }
        Command::ListSessions
    }

    /// The active row can jump from any page. Reuse the suffix only if removing that
    /// row leaves exactly the same prefix; otherwise continue the normal page walk.
    fn merge_turn_page(&mut self, id: &str) -> bool {
        let Some(index) = self.sessions.iter().position(|s| s.current && s.id == id) else {
            return false;
        };
        let Some(new) = self
            .session_pages
            .iter()
            .position(|s| s.current && s.id == id)
        else {
            return false;
        };
        if new > index
            || self.session_pages[new].pinned != self.sessions[index].pinned
            || self.session_pages[new].updated < self.sessions[index].updated
            || !self.session_pages.iter().filter(|s| s.id != id).eq(self
                .sessions
                .iter()
                .filter(|s| s.id != id)
                .take(self.session_pages.len() - 1))
        {
            return false;
        }
        self.sessions[new..=index].rotate_right(1);
        self.sessions[new] = self.session_pages.swap_remove(new);
        self.session_pages.clear();
        true
    }

    /// Modern list_sessions uses pinned-first, then descending conversation activity.
    /// Neither rename nor pin changes that activity. Let the engine break cross-group ties.
    fn patch_session(&mut self, purpose: Purpose, result: &Value) -> Option<()> {
        if !self.session_cache_ready {
            return None;
        }
        if purpose == Purpose::Rename {
            let id = self.conversation.session_id()?;
            let row = self.sessions.iter_mut().find(|s| s.current && s.id == id)?;
            let title = result["title"].as_str()?.trim();
            if title.is_empty() {
                return None;
            }
            row.title = first_line(title, 80);
        } else {
            let id = result["session_id"].as_str()?;
            let pinned = result["pinned"].as_bool()?;
            let index = self.sessions.iter().position(|s| s.id == id)?;
            let row = &self.sessions[index];
            if row.pinned != pinned {
                if self
                    .sessions
                    .iter()
                    .any(|s| s.pinned == pinned && s.updated == row.updated)
                {
                    return None;
                }
                let mut row = self.sessions.remove(index);
                row.pinned = pinned;
                let at = self
                    .sessions
                    .partition_point(|s| (s.pinned, &s.updated) > (pinned, &row.updated));
                self.sessions.insert(at, row);
            }
        }
        Some(())
    }

    pub(crate) fn mask_retiring_session(&mut self, id: &str, tab: u64) {
        self.retiring_sessions.insert(id.to_owned(), tab);
        for row in self.sessions.iter_mut().filter(|row| row.id == id) {
            row.open_elsewhere = false;
        }
    }

    /// Current connection state.
    pub fn connection(&self) -> &Connection {
        self.connection.as_ref().unwrap_or(&Connection::Starting)
    }

    pub(crate) fn check_guide(&self, guide: bool) -> Result<(), String> {
        if guide && !self.send_no_tools_supported {
            return Err("Update the Dial engine to use Live Guide without tools".into());
        }
        Ok(())
    }

    pub(crate) fn permits_companion_action(&self, reply: usize) -> bool {
        self.conversation
            .entries()
            .get(..reply)
            .and_then(|entries| {
                entries
                    .iter()
                    .rposition(|entry| matches!(entry, Entry::User(_)))
            })
            .is_some_and(|row| self.action_prompts.contains(&row))
    }

    /// Whether a new prompt can be sent now.
    pub fn can_send(&self) -> bool {
        matches!(self.connection(), Connection::Live { .. })
            && !self.conversation.turn_running()
            && !self.recovering
            && !self.applying_settings
    }

    /// Don't replace live turn controls with a history preview while recovery is waiting.
    pub(crate) fn history_loading(&self) -> bool {
        self.recovering && !self.conversation.turn_running()
    }

    /// Reserve one provider scan before it is dispatched (the worker acknowledges it later).
    pub fn discover_if_due(&mut self, now: Instant, interval: Duration) -> Option<Command> {
        let due = self.discovery_retry_at.map_or_else(
            || {
                self.last_discovery
                    .is_none_or(|last| now.saturating_duration_since(last) >= interval)
            },
            |retry_at| now >= retry_at,
        );
        if !due {
            return None;
        }
        self.start_discovery(now, Command::DiscoverModels)
    }

    pub fn refresh_models(&mut self, now: Instant) -> Option<Command> {
        self.start_discovery(now, Command::RefreshModels)
    }

    fn start_discovery(&mut self, now: Instant, command: Command) -> Option<Command> {
        if !matches!(self.connection(), Connection::Live { .. }) || self.discovering {
            return None;
        }
        self.last_discovery = Some(now);
        self.discovery_retry_at = None;
        self.discovering = true;
        Some(command)
    }

    pub fn spoken_replies(&self) -> bool {
        self.conversation
            .session_id()
            .is_some_and(|id| self.spoken_reply_sessions.contains(id))
    }

    pub fn set_spoken_replies(&mut self, enabled: bool) -> Option<Command> {
        let id = self.conversation.session_id()?;
        let changed = if enabled {
            self.spoken_reply_sessions.insert(id.to_owned())
        } else {
            self.spoken_reply_sessions.remove(id)
        };
        if self.voice.active() {
            self.voice.mute(!enabled)
        } else if changed && self.spoken_replies_supported {
            Some(Command::LiveMute(!enabled))
        } else if changed && !enabled {
            Some(Command::LiveSpeak(None))
        } else {
            None
        }
    }

    /// The Desktop composer starts the microphone silently unless this chat opted in.
    pub fn start_chat_voice(&mut self, spoken_replies: bool) -> Result<Option<Command>, String> {
        self.start_companion_chat_voice(spoken_replies, false)
    }

    pub fn start_companion_chat_voice(
        &mut self,
        spoken_replies: bool,
        wake_word: bool,
    ) -> Result<Option<Command>, String> {
        let muted = !spoken_replies;
        let mut command = self.start_voice_with_output(Some(muted), wake_word)?;
        if let Some(Command::LiveStart { muted: initial, .. }) = &mut command {
            *initial = Some(muted);
            self.voice.mute(muted);
        }
        Ok(command)
    }

    /// Start voice mode, or talk again while it waits. Replies are asked to suit speech unless
    /// the user set their own `voice.live.instructions`.
    #[cfg(test)]
    pub fn start_voice(&mut self) -> Result<Option<Command>, String> {
        self.start_companion_voice(false)
    }

    pub fn start_companion_voice(&mut self, wake_word: bool) -> Result<Option<Command>, String> {
        self.start_voice_with_output(None, wake_word)
    }

    fn start_voice_with_output(
        &mut self,
        muted: Option<bool>,
        wake_word: bool,
    ) -> Result<Option<Command>, String> {
        if !matches!(self.connection(), Connection::Live { .. }) {
            return Err("Dial is not connected".into());
        }
        if wake_word && !(self.live_wake_word_supported && self.live_wake_routes_supported) {
            return Err("Update the Dial engine to route wake words to the selected chat".into());
        }
        // The session microphone is independent of the running turn; unlike one-shot
        // live_listen, starting it does not submit a turn.
        let custom = self
            .settings
            .as_ref()
            .and_then(|s| s.get("voice.live.instructions"))
            .and_then(|s| s.value.as_str())
            .is_some_and(|text| !text.trim().is_empty());
        let instructions = (!custom && muted != Some(true)).then(|| voice::SPOKEN_STYLE.to_owned());
        Ok(self.voice.start_with_wake_word(instructions, wake_word))
    }

    /// The voice panel's main control: stop what is being read aloud, or reopen the microphone.
    pub fn voice_tap(&mut self) -> Option<Command> {
        self.voice.tap()
    }

    /// Stop the turn voice mode started from a misheard request.
    pub fn voice_cancel(&mut self) -> Option<Command> {
        self.voice.cancel(self.conversation.turn_running())
    }

    /// "Read aloud" on a reply, or stop reading with `None`.
    pub fn read_aloud(&self, text: Option<String>) -> Result<Command, String> {
        if !matches!(self.connection(), Connection::Live { .. }) {
            return Err("Dial is not connected".into());
        }
        Ok(Command::LiveSpeak(text.filter(|t| !t.trim().is_empty())))
    }

    /// The requests that delete sessions `ids`. The engine refuses to delete its active session,
    /// so when the session on screen is among them a fresh one opens first and it goes last.
    pub fn delete_sessions(&mut self, ids: &[String]) -> Result<Vec<Command>, String> {
        let current = self.conversation.session_id().map(str::to_owned);
        let includes_current = current.as_ref().is_some_and(|c| ids.contains(c));
        if includes_current && self.conversation.turn_running() {
            return Err("Stop the running turn (Esc) before deleting the open session".into());
        }
        let mut commands: Vec<Command> = ids
            .iter()
            .filter(|id| Some(*id) != current.as_ref())
            .map(|id| Command::DeleteSession(id.clone()))
            .collect();
        if let Some(current) = current.filter(|_| includes_current) {
            commands.push(Command::NewSession(crate::engine::NewSessionSetup {
                keep_from: Some(current.clone()),
                ..Default::default()
            }));
            self.delete_after_switch.push(current);
        }
        Ok(commands)
    }

    /// Legacy engines can rename only the conversation they already have open.
    pub fn rename_session(&self, id: &str, title: &str) -> Result<Vec<Command>, String> {
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            return Err("A session needs a name".into());
        }
        if self
            .sessions
            .iter()
            .any(|row| row.id == id && row.title == title)
        {
            return Ok(Vec::new());
        }
        if self.conversation.session_id() != Some(id) || self.conversation.turn_running() {
            return Err("Update Dial Engine to rename saved chats or rename during a turn.".into());
        }
        Ok(vec![Command::Rename(title)])
    }

    /// The request that undoes the last turn; refused while one runs or before any prompt.
    pub fn undo(&self) -> Result<Command, String> {
        if self.conversation.turn_running() {
            return Err("Stop the running turn (Esc) before undoing".into());
        }
        if !self
            .conversation
            .entries()
            .iter()
            .any(|e| matches!(e, Entry::User(_)))
        {
            return Err("There is no turn to undo".into());
        }
        Ok(Command::Undo)
    }

    /// Reload after a change outside a turn (such as a move through the session tree).
    /// The engine worker waits for a consistent snapshot without stopping a concurrent turn.
    pub fn reload(&self) -> Result<Command, String> {
        if self.recovering {
            return Err("The conversation is already reloading".into());
        }
        Ok(Command::Recover)
    }

    /// A live voice event that belongs to the shown conversation (no `session_id` means this one).
    fn live_event_here(&self, body: &Value) -> bool {
        body["session_id"]
            .as_str()
            .is_none_or(|s| Some(s) == self.conversation.session_id())
    }

    /// The request that adds `text` to the running turn; refused when no turn runs.
    pub fn steer(
        &self,
        text: &str,
        scope: Option<crate::engine::TypeScope>,
    ) -> Result<Command, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Type the guidance to add".into());
        }
        if !self.conversation.turn_running() {
            return Err("Dial is not working on a turn; send this as a new prompt".into());
        }
        Ok(Command::Steer {
            text: text.to_owned(),
            scope,
        })
    }

    /// The request that sends the last prompt again; the engine refuses it unless that prompt
    /// went unanswered (a failed or stopped turn).
    pub fn retry(&self) -> Result<Command, String> {
        if self.conversation.turn_running() {
            return Err("Dial is still working on this turn".into());
        }
        if !self
            .conversation
            .entries()
            .iter()
            .any(|e| matches!(e, Entry::User(_)))
        {
            return Err("There is no prompt to retry".into());
        }
        Ok(Command::Retry {
            client_context: None,
            identity_context: None,
        })
    }

    /// The request that summarizes the conversation to free context; not while a turn runs.
    pub fn compact(
        &self,
        method: Option<String>,
        instructions: Option<String>,
    ) -> Result<Command, String> {
        if self.conversation.turn_running() {
            return Err("Stop the running turn (Esc) before compacting".into());
        }
        if self.conversation.entries().is_empty() {
            return Err("There is nothing to compact yet".into());
        }
        Ok(Command::Compact {
            method,
            instructions,
        })
    }

    /// Prefer the engine's effective limit over the model's catalog capacity.
    pub fn context_window(&self) -> Option<u64> {
        let current = self.current_model.as_ref()?;
        if current.context_window.is_some() {
            return current.context_window;
        }
        self.models
            .iter()
            .find(|m| m.provider == current.provider && m.model_id == current.model_id)
            .and_then(|m| m.context_window)
    }

    /// Actual loaded window reported by a local server, when probed.
    pub fn loaded_context_window(&self) -> Option<u64> {
        self.current_model.as_ref()?.loaded_context_window
    }

    /// Configured/requested context window before hardware or server capping.
    pub fn requested_context_window(&self) -> Option<u64> {
        self.current_model.as_ref()?.requested_context_window
    }
    /// Title of the session on screen.
    pub fn title(&self) -> String {
        let id = self.conversation.session_id();
        self.sessions
            .iter()
            .find(|s| Some(s.id.as_str()) == id)
            .map(|s| s.title.clone())
            .or_else(|| {
                self.conversation.entries().iter().find_map(|e| match e {
                    Entry::User(user) => Some(first_line(&user.text, 80)),
                    _ => None,
                })
            })
            .unwrap_or_else(|| "New chat".to_owned())
    }

    /// Paths changed by settled tool calls, or seen to change while a command ran, first change
    /// first, with a per-file revision.
    pub fn changed_paths(&self) -> Vec<(String, usize)> {
        let mut paths: Vec<(String, usize)> = Vec::new();
        for entry in self.conversation.entries() {
            if let Entry::Tool(tool) = entry
                && let Some(result) = &tool.result
            {
                for path in result.changed_paths.iter().chain(&result.observed_paths) {
                    if let Some((_, revision)) = paths.iter_mut().find(|(name, _)| name == path) {
                        *revision += 1;
                    } else {
                        paths.push((path.clone(), 1));
                    }
                }
            }
        }
        paths
    }

    /// Tool calls by state. A settled call with an unknown outcome counts as neither.
    pub fn tool_stats(&self) -> ToolStats {
        let mut stats = ToolStats::default();
        for entry in self.conversation.entries() {
            if let Entry::Tool(tool) = entry {
                match tool.result.as_ref().map(|r| r.succeeded()) {
                    None => stats.running += 1,
                    Some(Some(true)) => stats.succeeded += 1,
                    Some(Some(false)) => stats.failed += 1,
                    Some(None) => {}
                }
            }
        }
        stats
    }

    /// The request that closes the open question `question_id` with `reply`.
    pub fn answer_question(
        &self,
        question_id: &str,
        reply: Reply,
        answers: &[Answer],
    ) -> Result<Command, String> {
        let request = self
            .conversation
            .question()
            .ok_or("There is no open question")?;
        let question = QuestionRef::of(request)
            .filter(|q| q.question_id == question_id)
            .ok_or("That question is no longer open")?;
        let results = match reply {
            Reply::Cancel => Vec::new(),
            Reply::Answers => {
                let asked: Vec<&str> = request["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|q| q["id"].as_str())
                    .collect();
                let mut results = Vec::with_capacity(asked.len());
                for id in asked {
                    let answer = answers
                        .iter()
                        .find(|a| a.id == id)
                        .ok_or_else(|| format!("Answer every question (missing `{id}`)"))?;
                    let custom = answer
                        .custom
                        .as_deref()
                        .map(str::trim)
                        .filter(|text| !text.is_empty());
                    let mut result = json!({"id": id, "selectedOptions": answer.selected});
                    if let Some(custom) = custom {
                        result["customInput"] = json!(custom);
                    }
                    if !answer.images.is_empty() {
                        result["customInputImages"] = json!(answer.images);
                    }
                    results.push(result);
                }
                results
            }
        };
        Ok(Command::AnswerQuestion {
            question,
            kind: match reply {
                Reply::Answers => "answers",
                Reply::Cancel if self.question_skip_supported => "skip",
                Reply::Cancel => "cancel",
            }
            .to_owned(),
            results,
        })
    }

    /// Fold one update in; returns commands to send next.
    pub fn apply(&mut self, update: Update) -> Vec<Command> {
        let mut follow = Vec::new();
        match update {
            Update::Connected(ready) => {
                self.connect(&ready);
                self.session_cache_ready = false;
                if let Some(snapshot) = ready.raw.get("desktop_continuation") {
                    self.load_recovery_snapshot(snapshot);
                    follow.push(Command::Recover);
                    self.toast = Some("Reconnected to the background chat. Check any unfinished actions before retrying.".into());
                }
                self.session_review = None;
                if self.spoken_replies_supported && self.spoken_replies() {
                    follow.push(Command::LiveMute(false));
                }
                follow.extend([Command::ListSessions, Command::State]);
                follow.push(Command::GetSettings);
                self.discovering = false;
                self.discovery_retry_at = None;
                follow.extend(self.start_discovery(Instant::now(), Command::CachedModels));
            }
            Update::ConnectFailed(error) => self.connection = Some(Connection::Failed(error)),
            Update::SettingsWritten { .. } | Update::PresetSettled(_) => {} // Tab owns mutation lifecycle.
            Update::Requested { command, id } => {
                if matches!(command, Command::QuestionPresented(_)) {
                    return follow; // The worker-owning Tab settles the presentation receipt.
                }
                let (purpose, _, _) = command.request();
                if purpose == Purpose::LiveMicOpen {
                    self.voice.reopening();
                }
                if matches!(purpose, Purpose::Turn | Purpose::Recover) {
                    self.model_progress = None;
                    self.compacting = false;
                    self.background_compacting = false;
                    self.last_inference = None;
                    self.turn_output_tokens = None;
                }
                match &command {
                    Command::Steer { text, .. } => {
                        self.pending_notes.insert(id, text.clone());
                    }
                    Command::ListSessions
                    | Command::ListSessionsAfterTurn(_)
                    | Command::ListSessionsAfterRetirement(_) => {
                        self.session_turn_refresh = match &command {
                            Command::ListSessionsAfterTurn(id) if self.session_cache_ready => {
                                Some(id.clone())
                            }
                            _ => None,
                        };
                        self.session_cache_ready = false;
                        self.session_pages_cacheable = true;
                        if let Command::ListSessionsAfterRetirement(released) = &command {
                            // This request went out after release and supersedes earlier pages.
                            for (session, tab) in released {
                                if self.retiring_sessions.get(session) == Some(tab) {
                                    self.retiring_sessions.remove(session);
                                }
                            }
                        }
                        self.session_pages.clear();
                        self.session_page = Some((id, 0));
                    }
                    Command::ListSessionsPage { offset, after }
                        if self
                            .session_page
                            .is_some_and(|(current, _)| current == *after) =>
                    {
                        self.session_page = Some((id, *offset));
                    }
                    Command::MessagesPage {
                        offset,
                        after: None,
                    } => {
                        self.history_pages.clear();
                        self.history_page = Some((id, *offset));
                    }
                    Command::MessagesPage {
                        offset,
                        after: Some(after),
                    } if self
                        .history_page
                        .is_some_and(|(current, _)| current == *after) =>
                    {
                        self.history_page = Some((id, *offset));
                    }
                    _ => {}
                }
                if let Command::Send {
                    text,
                    images,
                    inline_images,
                    identity_context,
                    live,
                    ..
                } = &command
                {
                    let row = self.conversation.entries().len();
                    if live.as_ref().is_some_and(|prompt| prompt.guide) {
                        self.action_prompts.remove(&row);
                    } else {
                        self.action_prompts.insert(row);
                    }
                    self.conversation
                        .push_turn(text, images.len() + inline_images.len(), id);
                    if self.identity_context_supported {
                        self.conversation.set_prompt_identity_name(Some(
                            identity_context
                                .as_ref()
                                .map_or("Dial", |identity| identity.name.as_str()),
                        ));
                    }
                }
                if matches!(command, Command::Retry { .. } | Command::CompanionNotice(_)) {
                    self.conversation.expect_turn(id);
                }
                if purpose == Purpose::Recover {
                    self.recovering = true;
                    self.recovery_failed = false;
                }
                if purpose == Purpose::ApplySettings {
                    self.applying_settings = true;
                }
                self.pending.insert(id, purpose);
            }
            Update::RequestFailed { command, error } => {
                if matches!(command, Command::QuestionPresented(_)) {
                    return follow;
                }
                match &command {
                    Command::LiveStart { .. } => {
                        self.voice.started(Err(error.clone()));
                    }
                    Command::LiveMute(_) | Command::LiveMicrophone(_)
                        if self.voice.active() || self.spoken_replies_supported =>
                    {
                        if self.voice.push_to_talk
                            && matches!(command, Command::LiveMicrophone(false))
                        {
                            follow.extend(self.voice.stop_listening());
                        }
                        self.toast = Some(format!("Voice: {error}"));
                    }
                    Command::LiveStop | Command::LiveStopListening => self.voice.stopped(),
                    _ => {}
                }
                if matches!(
                    command,
                    Command::CachedModels | Command::DiscoverModels | Command::RefreshModels
                ) {
                    self.discovering = false;
                }
                if matches!(command, Command::Recover) {
                    self.recovery_failed();
                }
                if matches!(command, Command::MessagesPage { .. }) {
                    let from_truncation = self.history_page_from_truncation;
                    self.reset_history_pages();
                    self.recovering = false;
                    if from_truncation {
                        return follow;
                    }
                    self.recovery_failed();
                }
                if matches!(command, Command::ApplySettings) {
                    self.applying_settings = self
                        .pending
                        .values()
                        .any(|purpose| *purpose == Purpose::ApplySettings);
                }
                if matches!(
                    command,
                    Command::Send { .. } | Command::Retry { .. } | Command::CompanionNotice(_)
                ) && !self.conversation.turn_running()
                {
                    self.apply_after_turn(&mut follow);
                }
                self.toast = Some(format!("Could not {}: {error}", describe(&command)));
            }
            Update::Message(mut message) => {
                // Preserve delivery metadata and journal attachments before the shared
                // conversation model reduces the wire message to one of its row types.
                let index = self.conversation.entries().len();
                let mut sender = None;
                match &mut message {
                    Message::Event(event)
                        if event.kind == "notice"
                            && event.body["kind"].is_null()
                            && event.body["lane"].is_null() =>
                    {
                        let mail = &event.body["received_message"];
                        if let (Some(from), Some(text)) = (
                            mail["from"].as_str().filter(|s| !s.trim().is_empty()),
                            mail["text"].as_str(),
                        ) {
                            sender = Some((from.to_owned(), false));
                            event.body["message"] = Value::String(text.to_owned());
                        }
                    }
                    Message::Event(event) if event.kind == "replay_message" => {
                        replay_images(&mut event.body["message"]);
                        sender = journal_sender(&event.body["message"])
                            .map(|from| (from.to_owned(), true));
                        if sender.is_none() {
                            crate::legacy_text::project_user_message(&mut event.body["message"]);
                        }
                    }
                    Message::Response {
                        result: Ok(body), ..
                    } if body.get("messages").is_some() => {
                        if let Some(messages) = body["messages"].as_array_mut() {
                            for message in messages {
                                replay_images(message);
                                if journal_sender(message).is_none() {
                                    crate::legacy_text::project_user_message(message);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                self.message(&message, &mut follow);
                if let Some(sender) = sender
                    && self.conversation.entries().len() == index + 1
                {
                    self.received_from.insert(index, sender);
                }
            }
        }
        if !self.conversation.turn_running()
            || !matches!(self.connection(), Connection::Live { .. })
        {
            self.model_progress = None;
            self.compacting = false;
            self.background_compacting = false;
        }
        // A frame may be published before the worker acknowledges the follow-up request.
        self.recovering |= follow.contains(&Command::Recover);
        self.applying_settings |= follow.contains(&Command::ApplySettings);
        if self.conversation.needs_reload()
            && !self.recovering
            && !self.recovery_failed
            && self.history_page.is_none()
            && !self.conversation.turn_running()
            && matches!(self.connection(), Connection::Live { .. })
        {
            self.recovering = true;
            follow.push(Command::Recover);
        }
        follow
    }

    /// Replace the transcript and its Desktop display metadata as one projection.
    pub(crate) fn load_recovery_snapshot(&mut self, snapshot: &Value) -> bool {
        if !self.conversation.load_snapshot(snapshot) {
            return false;
        }
        self.action_prompts.clear();
        self.voice_prompts.clear();
        self.approval_previews = snapshot["pending_approvals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(approval_preview)
            .collect();
        self.approval_operations = snapshot["pending_approvals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(approval_operation)
            .collect();
        self.question_operation = snapshot.get("question").and_then(question_operation);
        (self.received_from, self.turn_files) = snapshot["messages"]
            .as_array()
            .map(|rows| replay_metadata(rows))
            .unwrap_or_default();
        true
    }

    fn recovery_failed(&mut self) {
        self.recovering = false;
        self.recovery_failed = true;
    }

    fn connect(&mut self, ready: &Ready) {
        self.voice.reset();
        self.conversation.new_connection(ready);
        self.action_prompts.clear();
        self.approval_previews.clear();
        self.approval_operations.clear();
        self.question_operation = None;
        if self.conversation.entries().is_empty() {
            self.received_from.clear();
            self.voice_prompts.clear();
            self.turn_files.clear();
        }
        self.pending.clear();
        self.pending_notes.clear();
        self.recovering = false;
        self.recovery_failed = false;
        self.reset_history_pages();
        self.applying_settings = false;
        self.ready_image_input = ready.raw["image_input"].as_bool();
        self.media_input = MediaInput::reported(&ready.raw, &ready.model);
        self.type_context_supported = ready.raw["features"]["type_context"].as_bool() == Some(true);
        self.client_context_supported =
            ready.raw["features"]["client_context"].as_bool() == Some(true);
        self.identity_context_supported =
            ready.raw["features"]["identity_context"].as_bool() == Some(true);
        self.live_identity_address_supported =
            ready.raw["features"]["live_identity_address"] == true;
        self.live_wake_word_supported = ready.raw["features"]["live_wake_word"] == true;
        self.live_wake_routes_supported = ready.raw["features"]["live_wake_chats"] == true
            && ready.raw["features"]["live_wake_routes"] == true;
        self.companion_notice_supported = ready.raw["features"]["companion_notice"] == true;
        self.companion_ack_supported = ready.raw["features"]["companion_ack"] == true;
        self.spoken_replies_supported = ready.raw["features"]["spoken_replies"] == true;
        self.live_images_supported =
            ready.raw["features"]["live_listen_images"].as_bool() == Some(true);
        self.prepare_local_model_supported =
            crate::engine::OptionalFields::of(ready).prepare_local_model;
        let supports = |method| {
            ready.raw["methods"]
                .as_array()
                .is_some_and(|methods| methods.iter().any(|m| m == method))
        };
        self.send_no_tools_supported = ready.raw["features"]["send_no_tools"] == true;
        self.question_skip_supported = ready.raw["question_input"]["skip"] == true;
        self.live_utterance_images_supported = self.live_images_supported
            && supports("live_images")
            && ready.raw["features"]["live_utterance_images"] == true;
        self.live_mic_control_supported = supports("live_mute") && supports("live_stop");
        self.live_identity_supported = supports("live_identity");
        self.session_messages_supported = supports("session_messages");
        self.rename_session_supported = supports("rename_session");
        self.connection = Some(Connection::Live {
            model: ready.model.clone(),
            engine_version: ready.engine_version.clone(),
        });
    }

    fn message(&mut self, message: &Message, follow: &mut Vec<Command>) {
        if self.conversation.apply(message)
            && matches!(message, Message::Event(e) if e.kind == "active_session")
        {
            self.session_cache_ready = false;
            self.session_turn_refresh = None;
            self.received_from.clear();
            self.voice_prompts.clear();
            self.turn_files.clear();
            self.action_prompts.clear();
            self.pending_notes.clear();
            self.recovering = false;
            self.recovery_failed = false;
            self.pending
                .retain(|_, purpose| *purpose != Purpose::Recover);
        }
        if let Message::Event(event) = message {
            match event.kind.as_str() {
                "approval" => {
                    if let Some((id, preview)) = approval_preview(&event.body) {
                        self.approval_previews.insert(id, preview);
                    }
                    if let Some((id, operation)) = approval_operation(&event.body) {
                        self.approval_operations.insert(id, operation);
                    }
                }
                "approval_resolved" => {
                    if let Some(id) = event.body["approval_id"].as_str() {
                        self.approval_previews.remove(id);
                        self.approval_operations.remove(id);
                    }
                }
                "question" => {
                    self.question_operation = question_operation(&event.body);
                }
                "question_closed" => {
                    self.question_operation = None;
                }
                "active_session" => {
                    self.approval_previews.clear();
                    self.approval_operations.clear();
                    self.question_operation = None;
                }
                _ => {}
            }
        }
        match message {
            Message::Response { id, method, result } => {
                let Some(purpose) = self.pending.remove(id) else {
                    return;
                };
                if result.is_err() {
                    self.pending_notes.remove(id);
                }
                if matches!(purpose, Purpose::Models | Purpose::ManualModelRefresh) {
                    self.discovering = false;
                }
                match (purpose, result) {
                    (Purpose::Sessions, result) => {
                        let Some((current, offset)) = self.session_page else {
                            return;
                        };
                        if current != *id {
                            return;
                        }
                        match result {
                            Ok(page) => {
                                let items =
                                    page["sessions"].as_array().map_or(&[][..], Vec::as_slice);
                                self.session_pages_cacheable &= items.iter().all(|row| {
                                    row["last_conversation_activity"]
                                        .as_str()
                                        .is_some_and(|s| !s.is_empty())
                                });
                                self.session_pages
                                    .extend(items.iter().filter_map(SessionSummary::from_wire));
                                self.session_pages_cacheable &= page["offset"] == offset
                                    && (self.session_pages.len() as u64).checked_sub(offset)
                                        == Some(items.len() as u64);
                                if let Some(next) =
                                    page["next_offset"].as_u64().filter(|n| *n > offset)
                                {
                                    if let Some(id) = self.session_turn_refresh.take()
                                        && self.session_pages_cacheable
                                        && next == items.len() as u64
                                        && page["total"] == self.sessions.len()
                                        && self.sessions.len() > items.len()
                                        && !self.deleted.contains(&id)
                                        && self.merge_turn_page(&id)
                                    {
                                        self.session_cache_ready = true;
                                        self.session_page = None;
                                        return;
                                    }
                                    follow.push(Command::ListSessionsPage {
                                        offset: next,
                                        after: *id,
                                    });
                                } else {
                                    self.session_page = None;
                                    let mut seen = HashSet::new();
                                    let count = self.session_pages.len();
                                    let fresh = std::mem::take(&mut self.session_pages)
                                        .into_iter()
                                        .filter(|s| {
                                            !self.deleted.contains(&s.id)
                                                && seen.insert(s.id.clone())
                                        })
                                        .map(|mut row| {
                                            if self.retiring_sessions.contains_key(&row.id) {
                                                row.open_elsewhere = false;
                                            }
                                            row
                                        })
                                        .collect();
                                    // Older engines only report journal writes; preserve their legacy ordering workaround.
                                    self.sessions =
                                        if page["sessions"].as_array().is_some_and(|rows| {
                                            rows.iter().any(|r| {
                                                r["last_conversation_activity"].is_string()
                                            })
                                        }) {
                                            fresh
                                        } else {
                                            keep_session_order(&self.sessions, fresh)
                                        };
                                    self.session_cache_ready = self.session_pages_cacheable
                                        && count == self.sessions.len()
                                        && page["total"] == count
                                        && self.sessions.iter().is_sorted_by(|a, b| {
                                            (a.pinned, &a.updated) >= (b.pinned, &b.updated)
                                        });
                                }
                            }
                            Err(error) => {
                                self.session_page = None;
                                self.session_pages.clear();
                                self.toast = Some(format!("Could not load sessions: {error}"));
                            }
                        }
                    }
                    (Purpose::Recover, Ok(snapshot)) => {
                        self.recovering = false;
                        if !self.load_recovery_snapshot(snapshot) {
                            self.recovery_failed();
                            self.toast = Some("The engine's recovery snapshot was incomplete; the view may be out of date".into());
                        } else {
                            let messages = snapshot["messages"].as_array();
                            if let Some(messages) = messages {
                                if has_compaction_truncation(messages) {
                                    // Older engines returned the compacted model view from
                                    // `recovery_snapshot` while `messages_page` already serves
                                    // the full active-branch archive. Page full history now.
                                    self.reset_history_pages();
                                    self.history_page_session =
                                        self.conversation.session_id().map(str::to_owned);
                                    self.history_page_from_truncation = true;
                                    follow.push(Command::MessagesPage {
                                        offset: 0,
                                        after: None,
                                    });
                                } else if let Some(id) =
                                    self.conversation.session_id().map(str::to_owned)
                                {
                                    self.reset_history_pages();
                                    self.read_sessions.push((
                                        id,
                                        recent_messages(messages).into_iter().cloned().collect(),
                                    ));
                                }
                            }
                        }
                    }
                    (Purpose::Recover, Err(error))
                        if error.code.as_deref() == Some("refused")
                            && (error.message.contains("messages_page")
                                || error.message.contains("budget")) =>
                    {
                        // Session exceeded the single-response recovery budget; load full
                        // history via `messages_page` and live interaction state via `state`.
                        self.reset_history_pages();
                        self.history_page_session =
                            self.conversation.session_id().map(str::to_owned);
                        self.history_page_from_truncation = false;
                        self.recovering = true;
                        follow.extend([
                            Command::MessagesPage {
                                offset: 0,
                                after: None,
                            },
                            Command::State,
                        ]);
                    }
                    (Purpose::MessagesPage, result) => {
                        let Some((current, offset)) = self.history_page else {
                            return;
                        };
                        if current != *id {
                            return;
                        }
                        match result {
                            Ok(page) => {
                                let items = page["messages"].as_array().into_iter().flatten();
                                self.history_pages.extend(items.cloned());
                                if let Some(next) =
                                    page["next_offset"].as_u64().filter(|n| *n > offset)
                                {
                                    follow.push(Command::MessagesPage {
                                        offset: next,
                                        after: Some(*id),
                                    });
                                } else {
                                    let mut messages = std::mem::take(&mut self.history_pages);
                                    let from_truncation = self.history_page_from_truncation;
                                    let target_session = self.history_page_session.take();
                                    let live = self.history_page_live.take();
                                    self.history_page = None;
                                    self.history_page_from_truncation = false;
                                    self.recovering = false;
                                    let same_session =
                                        target_session.as_deref().is_none_or(|wanted| {
                                            self.conversation
                                                .session_id()
                                                .is_none_or(|cur| cur == wanted)
                                        });
                                    if same_session
                                        && !self.conversation.turn_running()
                                        && (!from_truncation
                                            || !has_compaction_truncation(&messages))
                                    {
                                        let mut loaded_snapshot = false;
                                        if !from_truncation
                                            && let Some(Value::Object(mut live_map)) = live
                                        {
                                            live_map.insert(
                                                "messages".into(),
                                                Value::Array(std::mem::take(&mut messages)),
                                            );
                                            let mut snapshot = Value::Object(live_map);
                                            loaded_snapshot =
                                                self.conversation.load_snapshot(&snapshot);
                                            let Value::Array(rows) = snapshot["messages"].take()
                                            else {
                                                unreachable!(
                                                    "paged messages were inserted as an array"
                                                );
                                            };
                                            messages = rows;
                                        }
                                        if !loaded_snapshot {
                                            let sid = target_session.or_else(|| {
                                                self.conversation.session_id().map(str::to_owned)
                                            });
                                            self.conversation
                                                .load_history(sid.as_deref(), &messages);
                                        }
                                        self.action_prompts.clear();
                                        self.voice_prompts.clear();
                                        (self.received_from, self.turn_files) =
                                            replay_metadata(&messages);
                                        if !has_compaction_truncation(&messages)
                                            && let Some(id) = self.conversation.session_id()
                                        {
                                            self.read_sessions.push((
                                                id.to_owned(),
                                                recent_messages(&messages)
                                                    .into_iter()
                                                    .cloned()
                                                    .collect(),
                                            ));
                                        }
                                    }
                                }
                            }
                            Err(error) => {
                                // A refused or failed page never reaches the view or the read cache:
                                // say so, including on the older-engine fallback path.
                                let from_truncation = self.history_page_from_truncation;
                                self.reset_history_pages();
                                self.recovering = false;
                                self.toast = Some(format!("Could not reload the session: {error}"));
                                if !from_truncation {
                                    self.recovery_failed();
                                }
                            }
                        }
                    }
                    (Purpose::LiveStart, result) => {
                        let result = result.as_ref().map_err(ToString::to_string);
                        if let Err(error) = &result {
                            self.toast = Some(format!("Could not start voice mode: {error}"));
                        }
                        follow.extend(self.voice.started(result));
                    }
                    // A turn started from heard speech finished (`live_turn_done`).
                    (Purpose::Listen, result) => {
                        follow.push(
                            result
                                .as_ref()
                                .map_or(Command::ListSessions, |r| self.turn_refresh(r)),
                        );
                        self.apply_after_turn(follow);
                    }
                    (Purpose::LiveMicOpen, result) => {
                        if self.voice.mic_pending == Some(voice::MicPending::Opening)
                            && !matches!(result, Ok(reply) if reply["listening"] == true)
                        {
                            self.voice.listening_changed(
                                false,
                                Some("error"),
                                Some("Could not reopen the microphone"),
                            );
                        }
                    }
                    (Purpose::LiveMicClose, result) if self.voice.push_to_talk => {
                        // An old engine can accept live_mute but ignore the microphone
                        // field. Fail closed rather than leave a hands-free mic running.
                        if !matches!(result, Ok(reply) if reply["listening"] == false) {
                            follow.extend(self.voice.stop_listening());
                            self.voice.problem = Some(
                                "Could not confirm microphone release. Update the Dial engine."
                                    .into(),
                            );
                        }
                    }
                    (
                        Purpose::LiveImages
                        | Purpose::LiveSendHeld
                        | Purpose::LiveMute
                        | Purpose::LiveMicClose
                        | Purpose::Speak,
                        Ok(_),
                    ) => {}
                    // A spoken worker update could not start; let the microphone carry on.
                    (Purpose::Speak, Err(error)) if self.voice.active() => {
                        self.voice.announcement_speech(false);
                        self.toast = Some(format!("Could not read aloud: {error}"));
                    }
                    (Purpose::SessionMessages, Ok(read)) => {
                        if let (Some(id), Some(messages)) =
                            (read["session_id"].as_str(), read["messages"].as_array())
                            && !has_compaction_truncation(messages)
                        {
                            self.read_sessions.push((
                                id.to_owned(),
                                recent_messages(messages).into_iter().cloned().collect(),
                            ));
                        }
                    }
                    (Purpose::SessionMessages, Err(_)) => {}
                    // Ending voice mode after the engine's session is gone is not a problem.
                    (Purpose::LiveStop, _) => self.voice.stopped(),
                    (Purpose::State, Ok(state)) => {
                        if state["session_id"]
                            .as_str()
                            .is_some_and(|id| Some(id) != self.conversation.session_id())
                        {
                            return;
                        }
                        if self.session_review.is_none()
                            && state["session_id"]
                                .as_str()
                                .is_some_and(|id| Some(id) == self.conversation.session_id())
                        {
                            self.session_review = state
                                .get("session_review")
                                .filter(|report| report.is_object())
                                .cloned();
                        }
                        if let Some(current) = CurrentModel::from_wire(&state["current_model"]) {
                            self.current_model = Some(current);
                        }
                        if let Some(mode) = state["approval"].as_str() {
                            self.approval = Some(mode.to_owned());
                        }
                        if self.history_page.is_some()
                            && !self.history_page_from_truncation
                            && state["live"].is_object()
                        {
                            self.history_page_live = Some(state["live"].clone());
                        }
                    }
                    // Serialize cache and network reads so a late cache reply cannot
                    // replace fresh rows. A failed cache read still gets a live scan.
                    (Purpose::CachedModels, result) => {
                        if let Ok(page) = result
                            && let Some(rows) = page["models"].as_array()
                        {
                            self.models =
                                Arc::new(rows.iter().filter_map(ModelOption::from_wire).collect());
                        }
                        follow.push(Command::DiscoverModels);
                    }
                    (Purpose::Models, Err(error))
                        if error.code.as_deref() == Some("busy")
                            && error.message.ends_with(
                                " reads are already running; retry when one finishes",
                            ) =>
                    {
                        // The active-tab pump will retry after a cooldown. Keep the current list.
                        self.discovery_retry_at = Some(Instant::now() + MODEL_DISCOVERY_RETRY);
                    }
                    (Purpose::Models | Purpose::ManualModelRefresh, Ok(page)) => {
                        self.models = Arc::new(
                            page["models"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(ModelOption::from_wire)
                                .collect(),
                        );
                    }
                    // An engine without image listings answers with its chat list, whose rows have
                    // no `image_api`; that counts as no listing, not as image models.
                    (Purpose::ImageModels, Ok(page)) => {
                        let rows = page["models"].as_array().cloned().unwrap_or_default();
                        self.image_models = Some(
                            rows.into_iter()
                                .filter(|row| row.get("image_api").is_some())
                                .collect(),
                        );
                        self.rebuild_settings_view();
                    }
                    // Optional: the page keeps its built-in list, so a refusal is not an error.
                    (Purpose::ImageModels, Err(_)) => {
                        self.image_models = Some(Vec::new());
                        self.rebuild_settings_view();
                    }
                    (Purpose::SetApproval, Ok(result)) => {
                        if let Some(mode) = result["approval"].as_str() {
                            self.approval = Some(mode.to_owned());
                        }
                    }
                    // A switch can change the model, its reasoning levels and the approval mode.
                    (Purpose::ChangeSession, Ok(_)) => follow.push(Command::State),
                    (Purpose::SetModel | Purpose::SetThinking, Ok(result)) => {
                        if let Some(model) = result["model"].as_str() {
                            self.media_input = MediaInput::reported(result, model);
                        }
                        follow.push(Command::State);
                    }
                    // Titles and activity change when a turn settles; a session switch can also
                    // restore that session's model. `dial rpc` replays no history on a switch, so
                    // an opened or forked session's transcript is loaded from `recovery_snapshot`.
                    (Purpose::NewSession | Purpose::Resume, Ok(result)) => {
                        if purpose == Purpose::Resume {
                            follow.push(Command::Recover);
                            // The source was claimed elsewhere after the sidebar last looked.
                            if result["forked_from"]
                                .as_str()
                                .is_some_and(|s| !s.is_empty())
                            {
                                self.toast = Some(
                                    "That session is open in another Dial process, so Dial opened a copy of it".into(),
                                );
                            }
                        }
                        follow.extend(
                            self.delete_after_switch
                                .drain(..)
                                .map(Command::DeleteSession),
                        );
                        follow.extend([Command::ListSessions, Command::State]);
                    }
                    // A fork opens the copy, like `resume`.
                    (Purpose::Fork, Ok(_)) => {
                        follow.extend([Command::Recover, Command::ListSessions, Command::State])
                    }
                    (Purpose::Rename | Purpose::Pin, Ok(result)) => {
                        if self.patch_session(purpose, result).is_none() {
                            follow.push(Command::ListSessions);
                        }
                    }
                    (Purpose::Export, Ok(result)) => {
                        let path = result["path"].as_str().unwrap_or("the project folder");
                        self.toast = Some(format!("Exported to {path}"));
                    }
                    // The rewound conversation is reloaded whole; the engine reports what it did.
                    (Purpose::Undo, Ok(result)) => {
                        follow.extend([Command::Recover, Command::ListSessions]);
                        self.toast = Some(undo_summary(result));
                    }
                    // Compaction rewrites the history the conversation shows.
                    (Purpose::Compact, Ok(_)) => {
                        follow.extend([Command::Recover, Command::ListSessions]);
                    }
                    // A steer is a note inside the current turn, not a new prompt to undo or retry.
                    (Purpose::Steer, Ok(_)) => {
                        if let Some(text) = self.pending_notes.remove(id) {
                            self.conversation.apply_event(&dial_client::Event {
                                kind: "notice".into(),
                                body: json!({"kind":"steer", "lane":"user", "message":text}),
                            });
                        }
                    }
                    (Purpose::Steer, Err(error))
                        if error.code.as_deref() == Some("not_pending") =>
                    {
                        self.toast = Some(
                            "Dial finished before your note arrived; send it as a new prompt"
                                .into(),
                        );
                    }
                    (Purpose::DeleteSession, Ok(result)) => {
                        if let Some(id) = result["session_id"].as_str() {
                            self.sessions.retain(|s| s.id != id);
                            self.deleted.insert(id.to_owned());
                        }
                        // One refresh after the last of several deletes.
                        if !self.pending.values().any(|p| *p == Purpose::DeleteSession) {
                            follow.push(Command::ListSessions);
                        }
                    }
                    (Purpose::SettingsSchema, Ok(reference)) => {
                        self.settings_schema = reference["settings"].as_array().cloned();
                        self.rebuild_settings_view();
                    }
                    (Purpose::Settings, Ok(saved)) => {
                        if id.get() <= self.settings_saved_revision {
                            return;
                        }
                        let Some(rows) = crate::engine::saved_settings_rows(saved) else {
                            return;
                        };
                        self.settings = Some(SavedSetting::from_rows(rows));
                        self.settings_saved_revision = id.get();
                        self.rebuild_settings_view();
                    }
                    // Applying saved settings is independent of their persistence acknowledgement.
                    // Applying can change the model and the approval mode.
                    (Purpose::ApplySettings, Ok(_)) => {
                        self.applying_settings = self
                            .pending
                            .values()
                            .any(|purpose| *purpose == Purpose::ApplySettings);
                        follow.push(Command::State);
                    }
                    (Purpose::Turn, Ok(result)) => {
                        // Live voice already owns playback of both typed and heard turns.
                        if self.spoken_replies()
                            && !self.spoken_replies_supported
                            && !self.voice.active()
                            && result["interrupted"] != true
                            && result["session_id"].as_str() == self.conversation.session_id()
                            && let Some(text) = result["text"]
                                .as_str()
                                .filter(|text| !text.trim().is_empty())
                        {
                            follow.push(Command::LiveSpeak(Some(text.to_owned())));
                        }
                        if method == "retry" && self.identity_context_supported {
                            // A retry may replace the journaled prompt or append a continuation.
                            // Reload that turn's attribution instead of relabeling the old prompt.
                            follow.push(Command::Recover);
                        }
                        self.after_turn(Some(result), follow);
                    }

                    (
                        Purpose::Approve
                        | Purpose::Abort
                        | Purpose::QuestionPresented
                        | Purpose::Answer,
                        Ok(_),
                    ) => {}
                    // The conversation already shows a failed turn as an error row.
                    (Purpose::Turn, Err(_)) => self.after_turn(None, follow),
                    (Purpose::ApplySettings, Err(error))
                        if error.code.as_deref() == Some("busy")
                            && self.conversation.turn_running() =>
                    {
                        self.applying_settings = self
                            .pending
                            .values()
                            .any(|purpose| *purpose == Purpose::ApplySettings);
                        self.apply_pending = true;
                    }
                    (purpose, Err(error)) => {
                        // A valid selection can stick even if starting its local runtime failed.
                        if purpose == Purpose::SetModel {
                            follow.push(Command::State);
                        }
                        if purpose == Purpose::Recover {
                            self.recovery_failed();
                        }
                        if purpose == Purpose::ApplySettings {
                            self.applying_settings = self
                                .pending
                                .values()
                                .any(|purpose| *purpose == Purpose::ApplySettings);
                        }
                        if purpose == Purpose::NewSession {
                            self.delete_after_switch.clear();
                        }
                        let reason = if error.code.as_deref() == Some("busy") {
                            if error.message.starts_with("agent busy;") {
                                "Dial is still working; stop the turn first".to_owned()
                            } else {
                                error.message.clone() // Another writer may own the journal, not this turn.
                            }
                        } else {
                            error.to_string()
                        };
                        self.toast = Some(format!("{}: {reason}", purpose_label(purpose)));
                    }
                }
            }
            Message::Disconnected { .. } => {
                self.pending.clear();
                self.pending_notes.clear();
                self.recovering = false;
                self.reset_history_pages();
                self.applying_settings = false;
                self.apply_pending = false;
                self.voice.reset();
                self.connection = Some(Connection::Ended);
            }
            Message::Event(event) => match event.kind.as_str() {
                "runtime_update_progress" => {
                    if let Some(id) = event.body["progress_id"].as_u64()
                        && let Some(phase) = event.body["message"]
                            .as_str()
                            .and_then(crate::updates::install_status)
                    {
                        self.runtime_progress = Some(RuntimeProgress { id, phase });
                    }
                }
                "extension_progress" => {
                    if let Some(line) = event.body["message"].as_str()
                        && let Some(next) =
                            ExtensionProgress::next(self.extension_progress.as_ref(), line)
                    {
                        self.extension_progress = Some(next);
                    }
                }
                // A turn the engine started itself settles with this event, not with a response.
                "collaboration_turn"
                    if self.live_event_here(&event.body) && !self.conversation.turn_running() =>
                {
                    let result = &event.body["result"];
                    self.after_turn(result.is_object().then_some(result), follow);
                }
                "turn_files"
                    if event.body["session_id"]
                        .as_str()
                        .is_none_or(|s| Some(s) == self.conversation.session_id()) =>
                {
                    record_turn_files(
                        &mut self.turn_files,
                        &self.conversation,
                        &self.received_from,
                        &event.body["file_changes"],
                        event.body.get("changeset"),
                    );
                }
                "replay_message" if event.body["message"]["role"] == "dial_turn_files" => {
                    record_turn_files(
                        &mut self.turn_files,
                        &self.conversation,
                        &self.received_from,
                        &event.body["message"]["file_changes"],
                        event.body["message"].get("changeset"),
                    );
                }
                "model_progress" if self.reports_running_turn(event) => {
                    // A single compaction can span several inference and retry boundaries.
                    if let Some(active) = event.body["compacting"].as_bool() {
                        self.compacting = active;
                        if active {
                            self.background_compacting = false;
                        }
                    }
                    if let Some(active) = event.body["background_compacting"].as_bool() {
                        self.background_compacting = active;
                    }
                    let next: Option<ModelProgress> = match event.body.get("progress") {
                        Some(value) => serde_json::from_value(value.clone()).ok(),
                        None => self.model_progress,
                    };
                    // Older engines can report delayed prefill after generation has begun.
                    let next = match (self.model_progress, next) {
                        (Some(prev), Some(p))
                            if prev.phase == InferencePhase::Generating
                                && p.phase != InferencePhase::Generating =>
                        {
                            Some(prev)
                        }
                        (_, next) => next,
                    };
                    if event.body.get("progress").is_some() {
                        // Null is an explicit attempt boundary. Preserve cache evidence, but
                        // never reuse a prefill rate or an estimate after an exact correction.
                        self.last_inference = next.map(|mut p| {
                            if let Some(prev) = self.model_progress {
                                p.prompt_tokens = p.prompt_tokens.or(prev.prompt_tokens);
                                p.cached_tokens = p.cached_tokens.or(prev.cached_tokens);
                            }
                            p
                        });
                    }
                    self.model_progress = next;
                }
                "usage" if self.reports_running_turn(event) => {
                    let prompt_tokens = event.body["prompt_tokens"].as_u64();
                    let output_tokens = event.body["output_tokens"].as_u64();
                    if let Some(output) = output_tokens {
                        let total = self.turn_output_tokens.unwrap_or(0);
                        self.turn_output_tokens = Some(total.saturating_add(output));
                    }
                    let seconds = event.body["seconds"].as_f64();
                    let rate = |key: &str| {
                        event.body[key]
                            .as_f64()
                            .filter(|r| r.is_finite() && *r > 0.0)
                    };
                    let request_rate = rate("request_tokens_per_second").or_else(|| {
                        // Older servers reported only counts and elapsed time.
                        let (out, secs) = (output_tokens?, seconds?);
                        (out >= 8 && secs > 0.05).then(|| out as f64 / secs)
                    });
                    // Inference completion clears live presentation before usage arrives.
                    let prev = self.last_inference.filter(|p| p.request_secs.is_none());
                    let decode = prev.filter(|p| p.phase == InferencePhase::Generating);
                    let (tokens_per_second, rate_source) =
                        if let Some(native) = rate("decode_tokens_per_second") {
                            (Some(native), Some(RateSource::Native))
                        } else if let Some(p) = decode.filter(|p| {
                            p.tokens_per_second.is_some()
                                && (!p.estimated
                                    || p.rate_source == Some(RateSource::Native)
                                    || request_rate.is_none())
                        }) {
                            (p.tokens_per_second, p.rate_source)
                        } else {
                            (request_rate, request_rate.map(|_| RateSource::Request))
                        };
                    self.last_inference = Some(ModelProgress {
                        phase: InferencePhase::Generating,
                        processed_tokens: prev.and_then(|p| p.processed_tokens),
                        prompt_tokens: prompt_tokens.or_else(|| prev.and_then(|p| p.prompt_tokens)),
                        output_tokens: output_tokens
                            .or_else(|| decode.and_then(|p| p.output_tokens)),
                        tokens_per_second,
                        rate_source,
                        first_output_ms: event.body["first_output_ms"].as_u64(),
                        load_secs: event.body["load_secs"].as_f64(),
                        request_secs: seconds,
                        prefill_tokens_per_second: rate("prefill_tokens_per_second"),
                        request_tokens_per_second: request_rate,
                        cached_tokens: prev.and_then(|p| p.cached_tokens),
                        eta_secs: None,
                        estimated: output_tokens.is_none() && decode.is_some_and(|p| p.estimated),
                    });
                }
                "cached_usage" if self.reports_running_turn(event) => {
                    if let Some(read_tokens) = event.body["read_tokens"].as_u64() {
                        let mut next = self.last_inference.unwrap_or(ModelProgress {
                            phase: InferencePhase::Generating,
                            processed_tokens: None,
                            prompt_tokens: None,
                            output_tokens: None,
                            tokens_per_second: None,
                            rate_source: None,
                            first_output_ms: None,
                            load_secs: None,
                            request_secs: None,
                            prefill_tokens_per_second: None,
                            request_tokens_per_second: None,
                            cached_tokens: None,
                            eta_secs: None,
                            estimated: false,
                        });
                        next.cached_tokens = Some(read_tokens);
                        self.last_inference = Some(next);
                    }
                }
                "state_node"
                    if event.body["node"]["kind"] == "inference"
                        && event.body["node"]["parent"].is_null()
                        && event.body["node"]["result"]["phase"] == "completed" =>
                {
                    self.model_progress = None
                }
                "tool_call" | "retry" | "inference_done" => self.model_progress = None,
                "notice" if event.body["kind"] == "retry" => self.model_progress = None,
                "session_review"
                    if event.body["session_id"]
                        .as_str()
                        .is_some_and(|id| Some(id) == self.conversation.session_id()) =>
                {
                    self.session_review = event
                        .body
                        .get("report")
                        .filter(|report| report.is_object())
                        .cloned();
                }
                "context_usage" => {
                    self.context = event.body["tokens"].as_u64().map(|tokens| ContextUsage {
                        tokens,
                        estimated: event.body["estimated"].as_bool().unwrap_or_default(),
                    });
                }
                // Another session's size is unknown until the engine reports it.
                "active_session" => {
                    self.voice.wake_changed(false);
                    self.context = None;
                    self.session_review = event
                        .body
                        .get("session_review")
                        .filter(|report| report.is_object())
                        .cloned();
                    self.current_model = None;
                    self.model_progress = None;
                    self.last_inference = None;
                    self.turn_output_tokens = None;
                    self.reset_history_pages();
                    if self.spoken_replies_supported {
                        follow.push(Command::LiveMute(!self.spoken_replies()));
                    }
                }
                "live_transcript" => {
                    // Desktop never records one-shot; only speech the session microphone
                    // heard (identified by `utterance_id`) starts a voice turn here.
                    let Some(utterance) = event.body["utterance_id"].as_u64() else {
                        return;
                    };
                    let Some(id) = RequestId::for_voice_turn(utterance) else {
                        return;
                    };
                    if event.body["session_id"]
                        .as_str()
                        .is_some_and(|s| Some(s) != self.conversation.session_id())
                    {
                        return;
                    }
                    let text = event.body["text"].as_str().unwrap_or_default();
                    if let Some(ids) = event.body["image_ids"].as_array() {
                        self.accepted_voice_images
                            .extend(ids.iter().filter_map(|id| id.as_str().map(str::to_owned)));
                    }
                    self.pending.insert(id, Purpose::Listen);
                    let row = self.conversation.entries().len();
                    self.action_prompts.insert(row);
                    self.voice_prompts.insert(row);
                    self.conversation.push_turn(text, 0, id);
                    self.conversation
                        .set_prompt_identity_name(event.body["identity_name"].as_str());
                    if self.voice.transcript(utterance, text) {
                        follow.push(Command::Abort);
                    }
                }
                "live_listening" if self.live_event_here(&event.body) => {
                    let listening = event.body["listening"].as_bool().unwrap_or_default();
                    self.voice.listening_changed(
                        listening,
                        event.body["reason"].as_str(),
                        event.body["message"].as_str(),
                    );
                    if self.voice.mic_pending == Some(voice::MicPending::Recovering) {
                        self.voice.mic_attempt = event.body["attempt"].as_u64();
                    }
                    if listening && self.voice.listening {
                        self.voice.source = event.body["source"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && !s.contains(['/', '\\']))
                            .map(str::to_owned);
                    }
                }
                "live_wake" if self.live_event_here(&event.body) => {
                    self.voice.wake_changed(event.body["active"] == true);
                }
                "live_voice_preview"
                    if event.session_id().is_some()
                        && self.live_event_here(&event.body)
                        && !self.voice.wake_word
                        && !self.voice.stopping()
                        && self.voice.hearing_id().is_some()
                        && self.voice.hearing_id() == event.body["utterance_id"].as_u64() =>
                {
                    self.voice.held_token = event.body["held_token"]
                        .as_str()
                        .filter(|token| !token.is_empty())
                        .map(str::to_owned);
                    self.voice.speech_preview = event.body["text"]
                        .as_str()
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .map(str::to_owned);
                }
                "live_wake_preview"
                    if event.session_id().is_some() && self.live_event_here(&event.body) =>
                {
                    if let (Some(id), Some(text)) = (
                        event.body["utterance_id"].as_u64(),
                        event.body["text"].as_str(),
                    ) {
                        self.voice.preview_wake(id, text);
                    }
                }
                "live_utterance" => {
                    if let Some(utterance) = event.body["utterance_id"].as_u64() {
                        self.voice.utterance(
                            utterance,
                            event.body["queued"].as_bool().unwrap_or_default(),
                        );
                    }
                    // Speech that steers the running turn shows at once as the user's note in
                    // it; the turn goes on and reads it at its next step.
                    let text = event.body["text"].as_str().unwrap_or_default().trim();
                    if (text.is_empty() || event.body["steered"] == true)
                        && let Some(id) = event.body["utterance_id"].as_u64()
                    {
                        self.voice.utterance_resolved(id);
                    }
                    if event.body["steered"] == true
                        && !text.is_empty()
                        && self.live_event_here(&event.body)
                    {
                        self.conversation.apply_event(&dial_client::Event {
                            kind: "notice".into(),
                            body: json!({"kind":"steer", "lane":"user", "message":text}),
                        });
                    }
                }
                // Companion's short spoken answer to that speech, while the turn goes on.
                "live_side_reply" => {
                    let text = event.body["text"].as_str().unwrap_or_default().trim();
                    if !text.is_empty() && self.live_event_here(&event.body) {
                        self.conversation.apply_event(&dial_client::Event {
                            kind: "notice".into(),
                            body: json!({"kind":"side_reply", "lane":"assistant", "message":text,
                                "spoken":event.body["spoken"]}),
                        });
                    }
                }
                "live_hearing" => {
                    let hearing = event.body["hearing"].as_bool().unwrap_or_default();
                    if let Some(id) = event.body["utterance_id"].as_u64() {
                        if hearing {
                            self.voice.hearing_utterance(id);
                        }
                        self.voice.hearing_changed(id, hearing);
                    }
                }
                "live_queue" => {
                    let queued = event.body["queued"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|item| item["text"].as_str().map(str::to_owned))
                        .collect();
                    self.voice.queue_changed(queued);
                }
                "live_level" => {
                    let level = event.body["level"].as_f64().unwrap_or_default();
                    let speech = event.body["speech"].as_bool().unwrap_or_default();
                    self.voice.heard_level(level, speech);
                }
                "live_speech_queue" => {
                    if let Some(delta) = event.body["delta"].as_i64() {
                        self.voice.speech_queue_changed(delta);
                    }
                }
                "live_speech" => {
                    let speaking = event.body["speaking"].as_bool().unwrap_or_default();
                    if !self.voice.active() || event.body["speech_request_id"].is_null() {
                        self.voice.speech(speaking);
                    } else {
                        // Explicit speech in voice mode: a worker update.
                        self.voice.announcement_speech(speaking);
                        self.voice.speech(speaking);
                    }
                }
                "live_turn_done" => {
                    if let Some(utterance) = event.body["utterance_id"].as_u64()
                        && let Some(id) = RequestId::for_voice_turn(utterance)
                        && self.pending.contains_key(&id)
                    {
                        let result = if let Some(error) = event.body.get("error") {
                            Err(dial_client::RpcError {
                                code: error["code"].as_str().map(str::to_owned),
                                message: error["message"]
                                    .as_str()
                                    .unwrap_or("voice turn failed")
                                    .to_owned(),
                            })
                        } else {
                            Ok(event.body["result"].clone())
                        };
                        self.voice
                            .turn_done(utterance, result.as_ref().map_err(ToString::to_string));
                        self.message(
                            &Message::Response {
                                id,
                                method: "live_listen".into(),
                                result,
                            },
                            follow,
                        );
                    }
                }
                // A read-out failed, in voice mode or one asked for with "Read aloud".
                "live_error" => {
                    if let Some(id) = event.body["utterance_id"].as_u64() {
                        self.voice.utterance_resolved(id);
                    }
                    if self.voice.active() && !event.body["speech_request_id"].is_null() {
                        self.voice.announcement_speech(false);
                    }
                    let message = event.body["message"].as_str().unwrap_or("speech failed");
                    self.toast = Some(format!("Voice: {message}"));
                }
                _ => {}
            },
            Message::ProtocolError(_) => {}
        }
    }

    /// Refresh saved values immediately; rebuild this engine only between turns.
    pub fn saved_settings(&mut self, turn_queued: bool) -> Vec<Command> {
        if turn_queued || self.conversation.turn_running() {
            self.apply_pending = true;
            vec![Command::GetSettings]
        } else {
            if matches!(self.connection(), Connection::Live { .. }) {
                self.applying_settings = true;
            }
            vec![Command::GetSettings, Command::ApplySettings]
        }
    }

    fn reset_history_pages(&mut self) {
        self.history_page = None;
        self.history_pages.clear();
        self.history_page_session = None;
        self.history_page_from_truncation = false;
        self.history_page_live = None;
    }

    pub fn applying_saved_settings(&self) -> bool {
        self.apply_pending || self.applying_settings
    }

    /// Whether a progress or usage event belongs to the turn this view shows as running. Turns
    /// started by the engine have no request of ours to match.
    fn reports_running_turn(&self, event: &dial_client::Event) -> bool {
        self.conversation.turn_running()
            && event.body["session_id"]
                .as_str()
                .is_none_or(|id| Some(id) == self.conversation.session_id())
            && match event.request_id() {
                Some(id) => {
                    matches!(self.pending.get(&id), Some(Purpose::Turn | Purpose::Listen))
                }
                None => self.conversation.engine_turn(),
            }
    }

    /// Refresh what a settled turn changed. `None` when it failed.
    fn after_turn(&mut self, result: Option<&Value>, follow: &mut Vec<Command>) {
        match result {
            Some(result) => {
                follow.push(self.turn_refresh(result));
                // Keep the session's preview copy current.
                if self.session_messages_supported
                    && let Some(id) = self.conversation.session_id()
                {
                    follow.push(Command::SessionMessages(id.to_owned()));
                }
            }
            None => follow.push(Command::ListSessions),
        }
        self.apply_after_turn(follow);
    }

    fn apply_after_turn(&mut self, follow: &mut Vec<Command>) {
        if std::mem::take(&mut self.apply_pending) {
            self.applying_settings = true;
            follow.push(Command::ApplySettings);
        }
    }
}

fn replay_images(message: &mut Value) {
    if message["role"] == "tool"
        && let Some(images) = message["dial_images"].as_array()
    {
        let refs: Vec<_> = images
            .iter()
            .filter_map(|r| r["uri"].as_str())
            .map(|uri| json!({"uri":uri}))
            .collect();
        if !refs.is_empty() && (message["data"].is_null() || message["data"].is_object()) {
            message["data"]["dial_images"] = Value::Array(refs);
        }
    }
}

/// A count from a reply field: a list's length, or the number an older engine sent instead.
fn count(value: &Value) -> u64 {
    match value {
        Value::Array(items) => items.len() as u64,
        Value::Number(n) => n.as_u64().unwrap_or_default(),
        _ => 0,
    }
}

/// Whether the undo rewound the conversation (`dropped` counts messages, not turns).
fn undo_rewound(result: &Value) -> bool {
    count(&result["dropped"]) > 0
}

/// How far an undo got: the engine's `outcome`, or, from an engine that predates it, the same
/// reading of the reply's fields.
fn undo_outcome(result: &Value) -> &str {
    if let Some(outcome) = result["outcome"].as_str() {
        return outcome;
    }
    let files = &result["files"];
    let changed = count(&files["restored"]) + count(&files["removed"]) > 0;
    if !changed && !undo_rewound(result) {
        return "no_change";
    }
    let failed = ["rollback_error", "rewind_error", "cleanup_error"]
        .iter()
        .any(|key| result[*key].as_str().is_some_and(|s| !s.is_empty()));
    let incomplete = count(&files["warnings"]) + count(&files["unrestorable"]) > 0;
    if failed || incomplete {
        "partial"
    } else {
        "complete"
    }
}

/// What `undo` did, in a sentence: whether it finished, whether the conversation was rewound or
/// kept, how many files it put back, and any trouble. The model owns this notice.
fn undo_summary(result: &Value) -> String {
    let files = count(&result["files"]["restored"]) + count(&result["files"]["removed"]);
    let error = ["rollback_error", "rewind_error", "cleanup_error"]
        .iter()
        .find_map(|key| result[*key].as_str().filter(|s| !s.is_empty()));
    let warning = result["files"]["warnings"]
        .as_array()
        .and_then(|items| items.first())
        .and_then(Value::as_str);
    let rewound = undo_rewound(result);
    let restored = match files {
        0 => String::new(),
        1 => "; restored 1 file".to_owned(),
        n => format!("; restored {n} files"),
    };
    let mut summary = match undo_outcome(result) {
        // Nothing changed: a warning or error must not read as a clean "Nothing to undo".
        "no_change" if error.is_some() || warning.is_some() => {
            "Undo changed nothing; the conversation was kept".to_owned()
        }
        "no_change" => "Nothing to undo".to_owned(),
        "partial" => format!(
            "Undo did not finish; the conversation was {}{restored}",
            if rewound { "rewound" } else { "kept" }
        ),
        _ => match files {
            0 => "Undid the last turn".to_owned(),
            1 => "Undid the last turn and restored 1 file".to_owned(),
            n => format!("Undid the last turn and restored {n} files"),
        },
    };
    if let Some(detail) = error.or(warning) {
        summary.push_str(&format!(" ({detail})"));
    }
    let unrestorable = count(&result["files"]["unrestorable"]);
    if unrestorable > 0 {
        summary.push_str(&format!("; {unrestorable} could not be restored"));
    }
    summary
}

fn describe(command: &Command) -> &'static str {
    match command {
        Command::Send { .. } => "send the prompt",
        Command::CompanionNotice(_) => "send the Companion update",
        Command::Approve { .. } => "answer the approval",
        Command::Abort => "stop the turn",
        Command::ListSessions
        | Command::ListSessionsAfterTurn(_)
        | Command::ListSessionsAfterRetirement(_)
        | Command::ListSessionsPage { .. } => "load sessions",
        Command::NewSession(_) => "start a session",
        Command::Resume(_) => "open the session",
        Command::SessionMessages(_) => "read the session",
        Command::DeleteSession(_) => "delete the session",
        Command::SettingsSchema => "load the settings reference",
        Command::GetSettings => "load settings",
        Command::ApplySettings => "apply settings",
        Command::Recover => "reload the session",
        Command::MessagesPage { .. } => "load conversation history",
        Command::State => "read the session settings",
        Command::CachedModels | Command::DiscoverModels | Command::RefreshModels => {
            "refresh models"
        }
        Command::ListImageModels => "load image models",
        Command::SetModel { .. } => "switch the model",
        Command::SetThinking { .. } => "set the reasoning level",
        Command::ChangeSession { .. } => "change the session",
        Command::SetApproval(_) => "set the approval mode",
        Command::QuestionPresented(_) => "show the question",
        Command::AnswerQuestion { .. } => "answer the question",
        Command::Rename(_) => "rename the session",
        Command::PinSession { .. } => "pin the session",
        Command::ForkSession(_) => "duplicate the session",
        Command::Export { .. } => "export the session",
        Command::Undo => "undo the last turn",
        Command::Steer { .. } => "add to the running turn",
        Command::Retry { .. } => "retry the prompt",
        Command::Compact { .. } => "compact the conversation",
        Command::LiveStart { .. } => "start voice mode",
        Command::LiveListen { .. } => "listen",
        Command::LiveImages(_) => "attach images to voice",
        Command::LiveSendHeld(_) => "send held speech",
        Command::LiveMute(_) => "mute voice replies",
        Command::LiveMicrophone(_) => "turn the microphone on or off",
        Command::LiveStop | Command::LiveStopListening => "end voice mode",
        Command::LiveSpeak(_) => "read aloud",
    }
}

fn purpose_label(purpose: Purpose) -> &'static str {
    match purpose {
        Purpose::Turn => "Turn failed",
        Purpose::Approve => "Approval not applied",
        Purpose::Abort => "Could not stop the turn",
        Purpose::Sessions => "Could not load sessions",
        Purpose::NewSession => "Could not start a session",
        Purpose::Resume => "Could not open the session",
        Purpose::SessionMessages => "Could not read the session",
        Purpose::DeleteSession => "Could not delete the session",
        Purpose::SettingsSchema => "Could not load the settings reference",
        Purpose::Settings => "Could not load settings",
        Purpose::ApplySettings => "Could not apply settings",
        Purpose::Recover => "Could not reload the session",
        Purpose::MessagesPage => "Could not load conversation history",
        Purpose::State => "Could not read the session settings",
        Purpose::CachedModels | Purpose::Models | Purpose::ManualModelRefresh => {
            "Could not load models"
        }
        Purpose::ImageModels => "Could not load image models",
        Purpose::SetModel => "Could not switch the model",
        Purpose::SetThinking => "Could not set the reasoning level",
        Purpose::ChangeSession => "Could not change the session",
        Purpose::SetApproval => "Could not set the approval mode",
        Purpose::QuestionPresented => "Could not show the question",
        Purpose::Answer => "Answer not accepted",
        Purpose::Rename => "Could not rename the session",
        Purpose::Pin => "Could not pin the session",
        Purpose::Fork => "Could not duplicate the session",
        Purpose::Export => "Could not export the session",
        Purpose::Undo => "Could not undo the last turn",
        Purpose::Steer => "Could not add to the running turn",
        Purpose::Compact => "Could not compact the conversation",
        Purpose::LiveStart => "Could not start voice mode",
        Purpose::Listen => "Could not listen",
        Purpose::LiveImages => "Could not attach images to voice",
        Purpose::LiveSendHeld => "Could not send held speech",
        Purpose::LiveMute => "Could not mute voice replies",
        Purpose::LiveMicOpen => "Could not open the microphone",
        Purpose::LiveMicClose => "Could not close the microphone",
        Purpose::LiveStop => "Could not end voice mode",
        Purpose::Speak => "Could not read aloud",
    }
}
