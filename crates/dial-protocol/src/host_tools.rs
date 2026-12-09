//! Canonical wire types for bidirectional Host Tool Packs (Desktop Browser/VM/Boards/Types and
//! optional external plugins like `dial-learn`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One tool exposed by a host client over `set_host_tools` / `host_tool_call` / `host_tool_result`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub defer_loading: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_modify_workspace: Option<bool>,
}

/// Named group of host tools owned by one subsystem (e.g. `desktop.browser`, `desktop.vm`, `learn`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostToolPackDescriptor {
    pub pack_id: String,
    pub version: String,
    pub tools: Vec<HostToolSpec>,
}

/// Incoming engine request asking the connected host to execute one registered host tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments: Value,
}

/// Host reply sent back to the engine via `host_tool_result`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostToolReply {
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
    #[serde(default)]
    pub is_error: bool,
}

impl HostToolReply {
    pub fn ok_text(call_id: impl Into<String>, output: impl Into<String>) -> Self {
        Self {
            call_id: call_id.into(),
            output: Some(output.into()),
            content: None,
            is_error: false,
        }
    }

    pub fn err_text(call_id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            call_id: call_id.into(),
            output: Some(message.into()),
            content: None,
            is_error: true,
        }
    }
}
