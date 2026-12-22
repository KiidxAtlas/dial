//! Host-provided tools for RPC sessions.
//!
//! The host registers tools with `set_host_tools`. When the model calls one, the agent emits a
//! `host_tool_call` event and blocks until the host answers with `host_tool_result`, the call
//! times out, or the turn is aborted. Calls go through the normal approval path before they reach
//! the host.

use super::Sender;
use crate::runtime::tool_output::ToolOutput;
use crate::tools::integrations::ext::{Tool, ToolContext};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

pub(in crate::rpc) const MAX_HOST_TOOLS: usize = 64;
const MAX_NAME_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 1024;
const MAX_SCHEMA_BYTES: usize = 16 * 1024;
const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const MAX_TIMEOUT_MS: u64 = 600_000;
const POLL: Duration = Duration::from_millis(50);

/// The host's answer to one forwarded call.
pub(in crate::rpc) struct HostResult {
    pub(in crate::rpc) body: HostBody,
    pub(in crate::rpc) is_error: bool,
}

/// What the host answered with.
pub(in crate::rpc) enum HostBody {
    /// `output`: plain text.
    Text(String),
    /// `content`: MCP content blocks (text, image, ...), rendered as an MCP tool result is, so a
    /// PNG, JPEG, GIF or WebP image reaches models that accept images.
    Content(Value),
}

/// Reads `host_tool_result` params: `call_id` and exactly one of `output` (a string) or `content`
/// (a non-empty array of content blocks, each an object with a string `type`).
pub(in crate::rpc) fn parse_result(params: &Value) -> Result<(&str, HostResult)> {
    let call_id = params["call_id"].as_str().context("call_id required")?;
    let is_error = params["is_error"].as_bool().unwrap_or(false);
    let body = match (params.get("output"), params.get("content")) {
        (Some(output), None) => HostBody::Text(
            output
                .as_str()
                .context("output must be a string")?
                .to_owned(),
        ),
        (None, Some(content)) => {
            let blocks = content
                .as_array()
                .filter(|blocks| !blocks.is_empty())
                .context("content must be a non-empty array of content blocks")?;
            ensure!(
                blocks.iter().all(|block| block["type"].is_string()),
                "each content block must be an object with a string type"
            );
            HostBody::Content(content.clone())
        }
        (Some(_), Some(_)) => anyhow::bail!("give output or content, not both"),
        (None, None) => anyhow::bail!("output or content required"),
    };
    Ok((call_id, HostResult { body, is_error }))
}

type Pending = BTreeMap<String, mpsc::SyncSender<HostResult>>;

/// Pending forwarded calls, keyed by `call_id`. The controller completes them while the actor's
/// turn is blocked on the call.
#[derive(Default)]
pub(in crate::rpc) struct HostBridge {
    pending: Mutex<Pending>,
    next: AtomicU64,
    registered: AtomicBool,
    declared: Mutex<Vec<String>>,
}

impl HostBridge {
    fn lock(&self) -> Result<MutexGuard<'_, Pending>> {
        self.pending
            .lock()
            .map_err(|_| anyhow::anyhow!("host tool state unavailable"))
    }

    /// Completes a pending call with a text answer (see [`HostBridge::answer`]); host URI and
    /// client file requests answer this way too.
    pub(in crate::rpc) fn complete(
        &self,
        call_id: &str,
        text: String,
        is_error: bool,
    ) -> Result<()> {
        self.answer(
            call_id,
            HostResult {
                body: HostBody::Text(text),
                is_error,
            },
        )
    }

    /// Completes a pending call. Unknown or already-finished call IDs are refused, so a late or
    /// repeated answer can never reach a different call.
    pub(in crate::rpc) fn answer(&self, call_id: &str, result: HostResult) -> Result<()> {
        let sender = self
            .lock()?
            .remove(call_id)
            .context("no host tool call is pending with that call_id")?;
        // The waiting call may have just given up; a closed receiver is not an error for the host.
        let _ = sender.send(result);
        Ok(())
    }

    /// Refuses a second registration. Host tools are registered once per RPC process because
    /// the agent cannot replace an extension tool schema after registration.
    pub(in crate::rpc) fn ensure_unregistered(&self) -> Result<()> {
        ensure!(
            !self.registered.load(Ordering::SeqCst),
            "host tools are already registered for this process"
        );
        Ok(())
    }

    /// Marks registration as done only after the agent accepted every tool.
    pub(in crate::rpc) fn mark_registered(&self, names: Vec<String>) {
        *self
            .declared
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = names;
        self.registered.store(true, Ordering::SeqCst);
    }

    /// Forgets the registration and every pending call, and returns the names that were declared
    /// so the caller can remove them from the session being left. Waiting calls end as cancelled.
    pub(in crate::rpc) fn reset(&self) -> Vec<String> {
        self.registered.store(false, Ordering::SeqCst);
        self.pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
        std::mem::take(
            &mut *self
                .declared
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
        )
    }

    fn open_call(&self) -> Result<(String, mpsc::Receiver<HostResult>)> {
        let id = format!("host-{}", self.next.fetch_add(1, Ordering::SeqCst) + 1);
        let (tx, rx) = mpsc::sync_channel(1);
        self.lock()?.insert(id.clone(), tx);
        Ok((id, rx))
    }

    fn close_call(&self, call_id: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(call_id);
        }
    }
}

/// Runs one forwarded call to completion. `deliver` publishes the request for `call_id` and
/// reports whether a client received it; `gone` reports whether the transport has failed.
/// The call ends on the host's answer, on `timeout`, or when `interrupt` is raised (abort).
pub(in crate::rpc) fn run_call(
    bridge: &HostBridge,
    interrupt: &AtomicBool,
    label: &str,
    timeout: Duration,
    deliver: impl FnOnce(&str) -> bool,
    gone: impl Fn() -> bool,
) -> ToolOutput {
    if interrupt.load(Ordering::SeqCst) {
        return ToolOutput::err(format!("{label} was cancelled before delivery"))
            .with_effects(crate::runtime::execution::Effects::None);
    }
    let (call_id, answers) = match bridge.open_call() {
        Ok(opened) => opened,
        Err(error) => {
            return ToolOutput::err(format!("{error:#}"))
                .with_effects(crate::runtime::execution::Effects::None);
        }
    };
    if !deliver(&call_id) {
        bridge.close_call(&call_id);
        return ToolOutput::err(format!(
            "{label} could not be delivered: no client is attached"
        ))
        .with_effects(crate::runtime::execution::Effects::None);
    }
    let deadline = Instant::now() + timeout;
    let outcome = loop {
        if interrupt.load(Ordering::SeqCst) || gone() {
            break Err(format!("{label} (request {call_id}) was cancelled"));
        }
        if Instant::now() >= deadline {
            break Err(format!(
                "{label} (request {call_id}) timed out after {} ms",
                timeout.as_millis()
            ));
        }
        match answers.recv_timeout(POLL) {
            Ok(result) => break Ok(result),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Err(format!("{label} (request {call_id}) was cancelled"));
            }
        }
    };
    bridge.close_call(&call_id);
    match outcome {
        Ok(result) => answered(result, label, &call_id),
        Err(message) => {
            ToolOutput::err(message).with_effects(crate::runtime::execution::Effects::Unknown)
        }
    }
}

/// The tool output for the host's answer. An error names the call, and its effects are unknown:
/// the host may have acted before failing.
fn answered(result: HostResult, label: &str, call_id: &str) -> ToolOutput {
    let mut output = match result.body {
        HostBody::Text(text) if result.is_error => ToolOutput::err(text),
        HostBody::Text(text) => ToolOutput::ok(text),
        HostBody::Content(content) => crate::tools::integrations::mcp::render_result(
            &json!({"content": content, "isError": result.is_error}),
        ),
    };
    if output.is_error {
        output.text = format!("{} ({label}, request {call_id})", output.text);
        output = output.with_effects(crate::runtime::execution::Effects::Unknown);
    }
    output
}

/// One host tool as declared in `set_host_tools` (re-exported from `dial-protocol`).
pub(in crate::rpc) use dial_protocol::host_tools::HostToolSpec;

/// Validates a `set_host_tools` payload. Every rejection names the offending tool.
pub(in crate::rpc) fn parse_specs(tools: &Value) -> Result<Vec<HostToolSpec>> {
    let items = tools
        .as_array()
        .context("set_host_tools requires params.tools as an array")?;
    ensure!(
        !items.is_empty(),
        "set_host_tools requires at least one tool"
    );
    ensure!(
        items.len() <= MAX_HOST_TOOLS,
        "set_host_tools accepts at most {MAX_HOST_TOOLS} tools"
    );
    let mut seen = BTreeSet::new();
    items
        .iter()
        .map(|item| {
            let name = item["name"].as_str().context("host tool requires a name")?;
            ensure!(
                !name.is_empty()
                    && name.chars().count() <= MAX_NAME_CHARS
                    && name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "host tool name {name:?} must be 1-{MAX_NAME_CHARS} characters of a-z, 0-9 or _"
            );
            ensure!(
                seen.insert(name.to_owned()),
                "duplicate host tool name {name:?}"
            );
            let description = item["description"]
                .as_str()
                .with_context(|| format!("host tool {name:?} requires a description"))?;
            ensure!(
                !description.trim().is_empty()
                    && description.chars().count() <= MAX_DESCRIPTION_CHARS,
                "host tool {name:?} description must be 1-{MAX_DESCRIPTION_CHARS} characters"
            );
            let parameters = item["parameters"].clone();
            ensure!(
                parameters["type"].as_str() == Some("object") && parameters.is_object(),
                "host tool {name:?} parameters must be a JSON object schema"
            );
            ensure!(
                parameters.to_string().len() <= MAX_SCHEMA_BYTES,
                "host tool {name:?} parameters exceed {MAX_SCHEMA_BYTES} bytes"
            );
            let timeout_ms = match item.get("timeout_ms") {
                None | Some(Value::Null) => DEFAULT_TIMEOUT_MS,
                Some(value) => value
                    .as_u64()
                    .filter(|ms| (1..=MAX_TIMEOUT_MS).contains(ms))
                    .with_context(|| {
                        format!("host tool {name:?} timeout_ms must be 1-{MAX_TIMEOUT_MS}")
                    })?,
            };
            let opt_flag = |field: &str, default: bool| -> Result<bool> {
                match item.get(field) {
                    None | Some(Value::Null) => Ok(default),
                    Some(value) => value
                        .as_bool()
                        .with_context(|| format!("host tool {name:?} {field} must be a boolean")),
                }
            };
            let read_only = opt_flag("read_only", false)?;
            let defer_loading = opt_flag("defer_loading", false)?;
            let may_modify_workspace = opt_flag("may_modify_workspace", !read_only)?;
            Ok(HostToolSpec {
                name: name.to_owned(),
                description: description.to_owned(),
                parameters,
                timeout_ms: Some(timeout_ms),
                read_only,
                defer_loading,
                may_modify_workspace: Some(may_modify_workspace),
            })
        })
        .collect()
}

/// A model-visible tool whose execution belongs to the host.
pub(in crate::rpc) struct HostTool {
    spec: HostToolSpec,
    bridge: Arc<HostBridge>,
    out: Sender,
    interrupt: Arc<AtomicBool>,
}

impl HostTool {
    pub(in crate::rpc) fn new(
        spec: HostToolSpec,
        bridge: Arc<HostBridge>,
        out: Sender,
        interrupt: Arc<AtomicBool>,
    ) -> Self {
        Self {
            spec,
            bridge,
            out,
            interrupt,
        }
    }
}

impl Tool for HostTool {
    fn name(&self) -> &str {
        &self.spec.name
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.spec.name,
                "description": self.spec.description,
                "parameters": self.spec.parameters,
            }
        })
    }

    fn needs_approval(&self, _args: &Value) -> bool {
        true
    }

    fn read_only_hint(&self) -> bool {
        self.spec.read_only
    }

    fn defer_loading(&self) -> bool {
        self.spec.defer_loading
    }

    fn may_modify_workspace(&self, _args: &Value) -> bool {
        self.spec
            .may_modify_workspace
            .unwrap_or(!self.spec.read_only)
    }

    fn resources(
        &self,
        _workspace: &crate::tools::Workspace,
        _args: &Value,
    ) -> Option<crate::tools::surface::resources::Access> {
        (self.spec.read_only && !self.may_modify_workspace(&Value::Null))
            .then(crate::tools::surface::resources::Access::default)
    }

    fn call(&self, _ctx: &ToolContext, args: &Value) -> ToolOutput {
        run_call(
            &self.bridge,
            &self.interrupt,
            &format!("host tool {}", self.spec.name),
            Duration::from_millis(self.spec.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS)),
            |call_id| {
                self.out.emit(json!({
                    "event":"host_tool_call",
                    "call_id": call_id,
                    "tool": self.spec.name,
                    "arguments": args,
                }))
            },
            || self.out.unavailable(),
        )
    }
}

#[cfg(test)]
mod tests;
