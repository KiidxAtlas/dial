//! Fingerprints of final outbound payloads. Never retains prompt text, media or credentials;
//! the latest tool definitions are kept so they can be shown as sent.
//! Common bytes describe serialized prompt parts, not provider tokenization or cache hits.
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, sync::Arc};

/// Compact JSON value sizes of the full logical prompt (even on a chained delta).
/// System messages embedded in history count there, not as a separate system field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct PromptBytes {
    pub system_bytes: usize,
    pub tool_schema_bytes: usize,
    pub history_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Observation {
    pub boundary: &'static str,
    pub transport: &'static str,
    /// Detail of the final attempt. Not part of prefix invalidation: a fresh socket still
    /// carries the same transport. Never include server messages or connection identifiers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<&'static str>,
    /// Sent as a delta over `previous_response_id`; prompt parts still describe the full prompt.
    pub chained: bool,
    pub payload_bytes: usize,
    pub sections: PromptBytes,
    pub payload_sha256: String,
    pub common_prompt_bytes: usize,
    pub prompt_bytes: usize,
    pub invalidation: &'static str,
    /// On `prompt_changed`, the request section holding the first differing part: `system`,
    /// `tools`, `messages` (or the provider's equivalent key). Earlier sections cost more cache.
    pub changed_part: Option<&'static str>,
}

#[derive(Default)]
pub(crate) struct Tracker {
    model: Value,
    transport: Option<&'static str>,
    parts: Vec<(&'static str, [u8; 32], usize)>,
    route: Option<&'static str>,
    latest: Option<Observation>,
    /// Tool definitions of the latest payload, exactly as sent.
    tools: Option<Arc<Value>>,
    /// The latest full request body, unless it is larger than [`MAX_KEPT_BODY`].
    body: Option<Vec<u8>>,
}

/// Larger bodies (mostly images) are not kept for a loop record.
const MAX_KEPT_BODY: usize = 4 * 1024 * 1024;

pub(crate) type Shared = Arc<Mutex<Tracker>>;
thread_local! { static ACTIVE: RefCell<Option<Shared>> = const { RefCell::new(None) }; }
pub(crate) struct Scope(Option<Shared>);
impl Scope {
    pub fn enter(tracker: Shared) -> Self {
        {
            let mut tracker = tracker.lock();
            tracker.latest = None;
            tracker.tools = None;
            tracker.body = None;
            tracker.route = None;
        }
        Self(ACTIVE.with(|active| active.replace(Some(tracker))))
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with(|active| active.replace(self.0.take()));
    }
}
impl Tracker {
    pub fn latest(&self) -> Option<Observation> {
        self.latest.clone()
    }
    pub fn tools(&self) -> Option<Arc<Value>> {
        self.tools.clone()
    }
    pub fn body(&self) -> Option<Value> {
        serde_json::from_slice(self.body.as_deref()?).ok()
    }
    fn observe(
        &mut self,
        bytes: &[u8],
        prompt: Option<&Value>,
        chained: bool,
        transport: &'static str,
    ) {
        // A chained delta is not a whole request; keep the prompt it continues instead.
        self.body = match prompt.filter(|_| chained) {
            Some(prompt) => serde_json::to_vec(prompt).ok(),
            None if bytes.len() <= MAX_KEPT_BODY => Some(bytes.to_vec()),
            None => None,
        }
        .filter(|body| body.len() <= MAX_KEPT_BODY);
        let parsed;
        let body = match prompt {
            Some(prompt) => prompt,
            None => {
                let Ok(body) = serde_json::from_slice::<Value>(bytes) else {
                    return;
                };
                parsed = body;
                &parsed
            }
        };
        // Preserve provider-specific message/block order. Fixed system and tools precede history.
        let body = body.get("request").unwrap_or(body);
        let mut parts = Vec::new();
        let mut sections = PromptBytes::default();
        for key in [
            "instructions",
            "system",
            "systemInstruction",
            "tools",
            "messages",
            "input",
            "contents",
        ] {
            let Some(value) = body.get(key) else { continue };
            let values: Vec<_> = value
                .as_array()
                .map(|a| a.iter().collect())
                .unwrap_or_else(|| vec![value]);
            let section = match key {
                "tools" => &mut sections.tool_schema_bytes,
                "messages" | "input" | "contents" => &mut sections.history_bytes,
                _ => &mut sections.system_bytes,
            };
            if value.is_array() {
                *section += 2 + values.len().saturating_sub(1); // brackets and separators
            }
            for value in values {
                let mut encoded =
                    serde_json::to_vec(&(key, value)).expect("JSON value serialization");
                // Reuse the fingerprint serialization, removing just `["key",` and `]`.
                *section += encoded.len() - (key.len() + 5);
                if key == "system" {
                    reset_attestation(&mut encoded);
                }
                parts.push((key, Sha256::digest(&encoded).into(), encoded.len()));
            }
        }
        // Transport does not change the prompt; a switch is reported only when the prompt held.
        let same_model = self.model == body["model"];
        let common = if same_model {
            self.parts
                .iter()
                .zip(&parts)
                .take_while(|(a, b)| a == b)
                .count()
        } else {
            0
        };
        let invalidation = if self.transport.is_none() {
            "initial"
        } else if !same_model {
            "model_changed"
        } else if common < self.parts.len() {
            "prompt_changed"
        } else if self.transport != Some(transport) {
            "transport_changed"
        } else {
            "none"
        };
        self.latest = Some(Observation {
            boundary: "final_provider_wire",
            transport,
            route: self.route,
            chained,
            payload_bytes: bytes.len(),
            sections,
            payload_sha256: dial_core::sha256_hex(bytes),
            common_prompt_bytes: parts[..common].iter().map(|p| p.2).sum(),
            prompt_bytes: parts.iter().map(|p| p.2).sum(),
            invalidation,
            changed_part: (invalidation == "prompt_changed")
                .then(|| parts.get(common).or(self.parts.get(common)).map(|p| p.0))
                .flatten(),
        });
        self.tools = body
            .get("tools")
            .or_else(|| body.pointer("/toolConfig/tools"))
            .cloned()
            .map(Arc::new);
        self.model = body["model"].clone();
        self.transport = Some(transport);
        self.parts = parts;
    }
}

/// The Claude billing header carries `cch=`, a hash of the whole request body, so it differs on
/// every request by construction. Restore its placeholder before fingerprinting the part, or the
/// first system block reports a prompt change that never reached the provider's prefix cache.
fn reset_attestation(encoded: &mut [u8]) {
    use super::anthropic::{CCH_PLACEHOLDER, CLAUDE_BILLING_PREFIX};
    let Some(start) = encoded
        .windows(CLAUDE_BILLING_PREFIX.len())
        .position(|w| w == CLAUDE_BILLING_PREFIX.as_bytes())
    else {
        return;
    };
    let from = start + CLAUDE_BILLING_PREFIX.len();
    let to = (from + 150).min(encoded.len());
    if let Some(at) = encoded[from..to].windows(4).position(|w| w == b"cch=") {
        let digits = from + at + 4;
        if let Some(slot) = encoded.get_mut(digits..digits + CCH_PLACEHOLDER.len() - 4) {
            slot.fill(b'0');
        }
    }
}
/// Tag the current attempt before serialization, including any HTTP retries on this route.
pub(crate) fn set_route(route: &'static str) {
    ACTIVE.with(|active| {
        if let Some(tracker) = active.borrow().as_ref() {
            tracker.lock().route = Some(route);
        }
    });
}
pub(crate) fn record(bytes: &[u8], transport: &'static str) {
    observe(bytes, None, false, transport);
}
/// `bytes` is `body` serialized for the wire. Passing the body skips re-parsing the whole request
/// (megabytes for a long session) just to fingerprint it.
pub(crate) fn record_value(bytes: &[u8], body: &Value, transport: &'static str) {
    observe(bytes, Some(body), false, transport);
}
/// `bytes` went on the wire; `prompt` is the full logical request a chained delta continues.
pub(crate) fn record_with_prompt(bytes: &[u8], prompt: Option<&Value>, transport: &'static str) {
    observe(bytes, prompt, prompt.is_some(), transport);
}
fn observe(bytes: &[u8], prompt: Option<&Value>, chained: bool, transport: &'static str) {
    ACTIVE.with(|active| {
        if let Some(tracker) = active.borrow().as_ref() {
            tracker.lock().observe(bytes, prompt, chained, transport);
        }
    });
}

/// Every named tool definition in a provider's `tools` value, including those grouped under a
/// namespace or `functionDeclarations`.
pub(crate) fn named_tools<'a>(tools: &'a Value, found: &mut Vec<(&'a str, &'a Value)>) {
    for tool in tools.as_array().into_iter().flatten() {
        let groups = ["tools", "functionDeclarations"].map(|key| &tool[key]);
        if groups.iter().any(|group| group.is_array()) {
            groups
                .into_iter()
                .for_each(|group| named_tools(group, found));
        } else if let Some(name) = ["/function/name", "/name", "/toolSpec/name"]
            .iter()
            .find_map(|path| tool.pointer(path)?.as_str())
        {
            found.push((name, tool));
        }
    }
}

#[derive(Default)]
struct ByteCounter(usize);

impl std::io::Write for ByteCounter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn json_bytes(value: &serde_json::Value) -> usize {
    let mut counter = ByteCounter::default();
    serde_json::to_writer(&mut counter, value).expect("JSON value serialization cannot fail");
    counter.0
}

/// Conservative wire cost of one attached image; `dial_images` stores only small JSON pointers.
pub const IMAGE_ESTIMATE_TOKENS: usize = 1_600;

/// One message's wire bytes split by what the provider receives: the portable copy, the
/// provider-native replay, and attached images (each image costs `IMAGE_ESTIMATE_TOKENS` tokens).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WireParts {
    pub portable: usize,
    pub native: usize,
    pub images: usize,
}

impl WireParts {
    /// Bytes the request carries: provider-native replay replaces the portable copy when larger.
    pub fn total(self) -> usize {
        self.portable.max(self.native) + self.images
    }
}

/// Serialized bytes of a message as a provider receives it, split into parts. Harness bookkeeping
/// (`dial_*`) never reaches the wire. Provider-native replay content is sent instead of, not beside,
/// the portable content/tool-call fields, so the larger of the two counts rather than their sum.
pub fn wire_parts(message: &serde_json::Value) -> WireParts {
    let Some(object) = message.as_object() else {
        return WireParts {
            portable: json_bytes(message),
            ..WireParts::default()
        };
    };
    let portable = object
        .iter()
        .filter(|(key, _)| !key.starts_with("dial_"))
        .map(|(key, value)| key.len() + 4 + json_bytes(value))
        .sum::<usize>()
        + 2;
    let native = object
        .get("dial_provider_content")
        .filter(|content| content.as_array().is_some_and(|items| !items.is_empty()))
        .map_or(0, |content| {
            json_bytes(content) + object.get("role").map_or(0, json_bytes) + 24
        });
    let images = object
        .get("dial_images")
        .and_then(serde_json::Value::as_array)
        .map_or(0, Vec::len);
    WireParts {
        portable,
        native,
        images: images * IMAGE_ESTIMATE_TOKENS * 4
            + super::media::message_tokens(message) as usize * 4,
    }
}

/// Serialized wire bytes of a message: see [`wire_parts`].
pub fn wire_message_bytes(message: &serde_json::Value) -> usize {
    wire_parts(message).total()
}

pub fn estimate_parts(messages: &[serde_json::Value], tools: &[serde_json::Value]) -> u64 {
    let bytes = messages.iter().map(wire_message_bytes).sum::<usize>()
        + tools.iter().map(json_bytes).sum::<usize>();
    dial_core::text::estimate_tokens_from_bytes(bytes as u64)
}

pub fn estimate(message: &Value) -> u64 {
    estimate_parts(std::slice::from_ref(message), &[]).max(
        message["dial_compaction_output_tokens"]
            .as_u64()
            .unwrap_or(0),
    )
}

pub mod counting;

#[cfg(test)]
mod tests;
