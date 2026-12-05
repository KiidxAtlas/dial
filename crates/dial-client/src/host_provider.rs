//! Bidirectional Host Tool Pack registration and dispatch for connected clients (Desktop Browser,
//! VM, Boards, Types, and external plugins like `dial-learn`).

use dial_protocol::{HostToolCall, HostToolPackDescriptor, HostToolReply, HostToolSpec};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

/// Implemented by any host subsystem that provides tools to a Dial engine over RPC.
pub trait HostToolProvider: Send + Sync {
    fn pack(&self) -> HostToolPackDescriptor;
    fn invoke(&self, call: &HostToolCall) -> HostToolReply;
}

/// Aggregates registered [`HostToolProvider`] packs, validates unique tool names, emits the
/// `set_host_tools` registration payload, and routes incoming `host_tool_call` events.
#[derive(Default)]
pub struct HostToolRegistry {
    providers: Vec<Box<dyn HostToolProvider>>,
    tool_owner: BTreeMap<String, usize>,
}

impl HostToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a provider pack, rejecting duplicate tool names across packs.
    pub fn register(&mut self, provider: Box<dyn HostToolProvider>) -> Result<(), String> {
        let pack = provider.pack();
        for tool in &pack.tools {
            if tool.name.trim().is_empty() {
                return Err(format!(
                    "pack `{}` contains an empty tool name",
                    pack.pack_id
                ));
            }
            if self.tool_owner.contains_key(&tool.name) {
                return Err(format!(
                    "duplicate host tool `{}` in pack `{}`",
                    tool.name, pack.pack_id
                ));
            }
        }
        let idx = self.providers.len();
        for tool in pack.tools {
            self.tool_owner.insert(tool.name, idx);
        }
        self.providers.push(provider);
        Ok(())
    }

    /// Returns every registered tool specification in deterministic order.
    pub fn specs(&self) -> Vec<HostToolSpec> {
        self.providers.iter().flat_map(|p| p.pack().tools).collect()
    }

    /// Builds the `params` object for the engine's `set_host_tools` RPC method.
    pub fn registration_params(&self) -> Value {
        json!({ "tools": self.specs() })
    }

    /// Routes an incoming `host_tool_call` to the owning provider pack.
    pub fn dispatch(&self, call: &HostToolCall) -> HostToolReply {
        let Some(&idx) = self.tool_owner.get(&call.name) else {
            return HostToolReply::err_text(
                call.call_id.clone(),
                format!("unknown host tool `{}`", call.name),
            );
        };
        self.providers[idx].invoke(call)
    }
}
