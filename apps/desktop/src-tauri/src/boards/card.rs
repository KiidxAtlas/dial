//! What the chat draws for a board call instead of a tool row: wiring to follow, or how new firmware
//! turned out. Built from the recorded call alone, so a reopened chat shows the same cards.
use super::wiring::{self, Plan};
use serde::Serialize;
use serde_json::Value;

/// Dial Desktop's own MCP server; another server's `board_wire` is not ours to draw.
const SERVER: &str = "mcp__dial_desktop__";

// The first line of a board reply, up to any detail. The app writes that line itself; everything
// after it may quote the board and is never read back.
pub const STILL_UPLOADING: &str = "The upload is still running";
pub const UPLOAD_FAILED: &str = "The upload failed";
pub const NO_CONSOLE: &str = "Uploaded, but no console was open to check it";
pub const CRASHED: &str = "Uploaded, then the new firmware crashed";
pub const NEVER_PRINTED: &str = "Uploaded, but the board never printed";
pub const VERIFIED: &str = "Upload verified: the board printed";
pub const UNCHECKED: &str = "Uploaded; its output was not checked";
pub const STILL_RUNNING: &str = "The program is still running on the board";
pub const SAVED: &str = "Saved ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Firmware {
    /// The call is still going.
    Working,
    /// The call answered before the upload ended.
    Pending,
    Failed,
    Crashed,
    Unverified,
    Uploaded,
    Verified,
    /// Saved on, or running from, a board's own Python prompt.
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Card {
    Wiring { plan: Plan },
    Firmware { state: Firmware, text: String },
}

/// The card for a call, if it has one. `result` is whether it failed and its text; without a
/// result, `running` tells a live call from an interrupted one.
pub fn card(name: &str, args: &Value, result: Option<(bool, &str)>, running: bool) -> Option<Card> {
    let tool = name.strip_prefix(SERVER)?;
    let Some((failed, text)) = result else {
        return (running && tool == "board_flash").then(|| Card::Firmware {
            state: Firmware::Working,
            text: "Uploading to the board".into(),
        });
    };
    let line = text.lines().next().unwrap_or_default();
    let state = match tool {
        // Checked again rather than trusted: the arguments are what the agent asked for.
        "board_wire" if !failed => {
            return wiring::from_args(args)
                .ok()
                .map(|plan| Card::Wiring { plan });
        }
        "board_flash" => match line {
            l if l.starts_with(STILL_UPLOADING) => Firmware::Pending,
            l if l.starts_with(UPLOAD_FAILED) => Firmware::Failed,
            l if l.starts_with(CRASHED) => Firmware::Crashed,
            l if l.starts_with(NEVER_PRINTED) => Firmware::Unverified,
            l if l.starts_with(NO_CONSOLE) && failed => Firmware::Unverified,
            l if l.starts_with(NO_CONSOLE) || l.starts_with(UNCHECKED) => Firmware::Uploaded,
            l if l.starts_with(VERIFIED) => Firmware::Verified,
            _ => return None,
        },
        "board_run" if !failed && line.starts_with(STILL_RUNNING) => Firmware::Running,
        "board_put" if !failed && line.starts_with(SAVED) => Firmware::Running,
        _ => return None,
    };
    let text = match tool {
        "board_run" => STILL_RUNNING,
        _ => line.trim_end_matches('.'),
    };
    Some(Card::Firmware {
        state,
        text: text.to_owned(),
    })
}

#[cfg(test)]
mod tests;
