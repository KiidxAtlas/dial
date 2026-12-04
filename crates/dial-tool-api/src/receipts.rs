//! Structured receipts for filesystem mutations and UI/browser/computer actions, plus
//! deterministic tool schema contract hashing.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Structured record of a tool's side effect on workspace files or state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutationReceipt {
    pub tool: String,
    pub paths: Vec<String>,
    pub bytes_written: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// Structured record of a UI/browser/computer action (click, type, key, navigate, screenshot).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiActionReceipt {
    pub tool: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_path: Option<String>,
}

/// Computes a deterministic SHA-256 hex digest of a tool's JSON schema definition so contract
/// tests catch accidental breaking schema edits immediately.
pub fn schema_contract_hash(schema: &Value) -> String {
    let canonical = serde_json::to_string(schema).unwrap_or_default();
    let digest = Sha256::digest(canonical.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}
