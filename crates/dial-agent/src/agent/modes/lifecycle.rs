//! Hooks shared by the parent's tool dispatch paths.
use super::super::Agent;
use crate::{llm::ToolCall, runtime::tool_output::ToolOutput};

pub(in crate::agent) trait Lifecycle {
    fn dispatched(&mut self, call: &ToolCall, output: &ToolOutput);
}

impl Lifecycle for Agent<'_> {
    fn dispatched(&mut self, call: &ToolCall, output: &ToolOutput) {
        self.modes.goal.record(&call.name, &call.arguments, output);
    }
}
