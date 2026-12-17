//! Shared saved-history transcript message classification.
//!
//! Used by the terminal UI (`dial-ui`), the RPC/Desktop/print client (`dial-client`), and
//! ACP session replay (`dial-app`) so every frontend classifies harness-written `user`-role
//! records identically and never drifts or shows internal harness text as user input.

use serde_json::Value;

/// How a harness-written `user`-role record should be presented on replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessLane {
    /// Internal plumbing kept out of user-facing transcripts.
    Hidden,
    /// Compaction summary or retained compaction context.
    Compaction,
    /// Context rollover / reset boundary.
    ContextReset,
    /// Automatic continuation or generated user turn.
    Continue,
    /// Exploration / investigation reminder.
    Investigation,
    /// Delegated worker or side-question result.
    Subagent,
    /// Harness recovery / correction notice.
    Recovery,
}

impl HarnessLane {
    /// Wire notice kind name for RPC / Desktop / print clients (`None` for [`Self::Hidden`]).
    pub const fn notice_kind(self) -> Option<&'static str> {
        match self {
            Self::Hidden => None,
            Self::Compaction => Some("compaction"),
            Self::ContextReset => Some("context_reset"),
            Self::Continue => Some("continue"),
            Self::Investigation => Some("investigation"),
            Self::Subagent => Some("subagent"),
            Self::Recovery => Some("recovery"),
        }
    }
}

/// Classification of a persisted `role == "user"` conversation record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserRecordClass {
    /// Human-authored input.
    User,
    /// Controller/harness-authored message stored under `role: "user"`.
    Harness(HarnessLane),
}

/// Marker keys on persisted `user`-role records written by the harness, paired with their lane.
pub const HARNESS_MARKERS: &[(&str, HarnessLane)] = &[
    ("dial_compaction_summary", HarnessLane::Compaction),
    ("dial_compaction_notes", HarnessLane::Compaction),
    ("dial_compaction_files", HarnessLane::Compaction),
    ("dial_compaction_critical", HarnessLane::Compaction),
    ("dial_snapcompact", HarnessLane::Compaction),
    ("dial_branch_summary", HarnessLane::Compaction),
    ("dial_context_rollover", HarnessLane::ContextReset),
    ("dial_continuation", HarnessLane::Continue),
    ("dial_generated_user", HarnessLane::Continue),
    ("dial_exploration_reminder", HarnessLane::Investigation),
    ("dial_worker_result", HarnessLane::Subagent),
    ("dial_side_result", HarnessLane::Subagent),
    ("dial_reminder", HarnessLane::Recovery),
    ("dial_companion_notice", HarnessLane::Hidden),
    ("dial_transient", HarnessLane::Hidden),
    ("dial_portable_rules", HarnessLane::Hidden),
    ("dial_context_notes", HarnessLane::Hidden),
];

/// Harness corrections sent as unmarked user messages; their opening words are controller-owned.
pub const HARNESS_PREFIXES: &[&str] = &[
    "<dial-notice",
    "Your tool call was unreadable:",
    "That looked like a tool call written as plain text",
];

/// Legacy unmarked compaction frame (`Session::compaction_message`).
pub const COMPACTION_FRAME: &str =
    "<summary>\nSummary of the earlier conversation (older messages were compacted away):\n";

/// Classify a persisted `role == "user"` record given its JSON object and extracted text.
pub fn classify_user_record(message: &Value, text: &str) -> UserRecordClass {
    let marked = HARNESS_MARKERS.iter().find(|(key, _)| {
        message
            .get(*key)
            .is_some_and(|value| !value.is_null() && *value != false)
    });
    if let Some((_, lane)) = marked {
        return UserRecordClass::Harness(*lane);
    }
    if message["dial_structured_text"] == true {
        return UserRecordClass::User;
    }
    if text.starts_with(COMPACTION_FRAME) {
        return UserRecordClass::Harness(HarnessLane::Compaction);
    }
    let trimmed = text.trim_start();
    if HARNESS_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
    {
        return UserRecordClass::Harness(HarnessLane::Recovery);
    }
    UserRecordClass::User
}

/// True when `message` is a `user`-role record written by the harness rather than typed by the user.
pub fn is_harness_user_message(message: &Value, text: &str) -> bool {
    message["role"] == "user"
        && matches!(
            classify_user_record(message, text),
            UserRecordClass::Harness(_)
        )
}

/// Return `text` with `<dial-notice ...>` and `</dial-notice>` envelope tags stripped.
pub fn strip_notice_tags(text: &str) -> String {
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

/// Display facts shared by saved-history consumers. Rich attachments and tool cards
/// stay on the source record for the individual renderers.
#[derive(Debug, PartialEq, Eq)]
pub enum ReplayItem<'a> {
    User {
        text: String,
        images: usize,
    },
    Harness {
        lane: HarnessLane,
        text: String,
    },
    Assistant {
        text: String,
        reasoning: String,
    },
    Tool {
        text: String,
        outcome: ToolFacts<'a>,
    },
    Other,
}

/// Unknown outcomes are distinct from failures, even if the output looks like an error.
#[derive(Debug, PartialEq, Eq)]
pub struct ToolFacts<'a> {
    pub status: Option<&'a str>,
    pub is_error: Option<bool>,
}

impl<'a> ToolFacts<'a> {
    /// Live events carry their own error flag; saved messages can also have worker or evidence flags.
    pub fn from_event(body: &'a Value) -> Self {
        let status = body["status"]
            .as_str()
            .or_else(|| body["dial_execution_status"].as_str());
        let is_error = match (status, body["is_error"].as_bool()) {
            (Some("error" | "blocked" | "skipped" | "timeout" | "aborted"), _)
            | (_, Some(true)) => Some(true),
            (Some("ok"), _) | (_, Some(false)) => Some(false),
            _ => None,
        };
        Self { status, is_error }
    }
}

fn content_text(content: &Value) -> (String, usize) {
    if let Some(text) = content.as_str() {
        return (text.to_owned(), 0);
    }
    let mut text = String::new();
    let mut images = 0;
    for part in content.as_array().into_iter().flatten() {
        match part["type"].as_str() {
            Some("image_url" | "image") => images += 1,
            Some("text") | None => {
                if let Some(value) = part["text"].as_str() {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(value);
                }
            }
            _ => {}
        }
    }
    (text, images)
}

/// Classify a persisted message, never a streaming delta.
pub fn classify_session_message(message: &Value) -> ReplayItem<'_> {
    match message["role"].as_str() {
        Some("user") => {
            let (mut text, images) = content_text(&message["content"]);
            if let Some(original) = message["dial_turn_draft"]["original"].as_str() {
                text = original.to_owned();
            }
            if let UserRecordClass::Harness(lane) = classify_user_record(message, &text) {
                return ReplayItem::Harness {
                    lane,
                    text: strip_notice_tags(&text),
                };
            }
            if message["dial_structured_text"] != true
                && let Some(answer) = text.strip_prefix("Recovery direction from the user: ")
            {
                text = answer.lines().next().unwrap_or_default().to_owned();
            }
            ReplayItem::User { text, images }
        }
        Some("assistant") => {
            let reasoning = message["reasoning_content"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    message["dial_provider_content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|part| part["type"] == "thinking")
                        .filter_map(|part| part["thinking"].as_str())
                        .collect::<String>()
                });
            ReplayItem::Assistant {
                text: content_text(&message["content"]).0,
                reasoning: if reasoning.trim().is_empty() {
                    String::new()
                } else {
                    reasoning
                },
            }
        }
        Some("tool") => {
            let child = &message["dial_child_tool_result"];
            let text = child["text"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| content_text(&message["content"]).0);
            let mut outcome = ToolFacts::from_event(message);
            for flag in [&child["is_error"], &message["dial_evidence"]["is_error"]] {
                if let Some(error) = flag.as_bool() {
                    outcome.is_error = Some(error || outcome.is_error == Some(true));
                }
            }
            ReplayItem::Tool { text, outcome }
        }
        _ => ReplayItem::Other,
    }
}

#[cfg(test)]
mod tests;
