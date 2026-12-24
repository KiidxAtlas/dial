//! Short tool definitions for local models (`assistance.local.simple`).
//!
//! Only the copy sent to the model shrinks. The complete parameters stay beside it under
//! [`FULL_PARAMETERS`], which the wire strips and call decoding validates against.
use crate::llm::tool_offer::{FULL_PARAMETERS, PUBLIC_ROUTES};
use serde_json::{Map, Value, json};

struct Simple {
    name: &'static str,
    /// Exact public actions this text describes. A group with any other action (a loaded
    /// specialist, a hook restriction) keeps its full definition so nothing loaded is hidden.
    /// Empty for ungrouped tools.
    actions: &'static [&'static str],
    /// Actions left in the offer when the group has several.
    shown: &'static [&'static str],
    description: &'static str,
    parameters: &'static [&'static str],
    required: &'static [&'static str],
}

const SIMPLE: &[Simple] = &[
    Simple {
        name: "read",
        actions: &["file"],
        shown: &["file"],
        description: "Read a file or list a directory. Lines are numbered as LINE:TEXT; the prefix is not part of the file. Use offset and limit for large files, or paths to read several at once.",
        parameters: &["path", "paths", "offset", "limit"],
        required: &[],
    },
    Simple {
        name: "edit",
        actions: &["modify"],
        shown: &["modify"],
        description: "Replace old_string with new_string in a file. Read the file first. Copy old_string exactly, without line-number prefixes, and include enough context to match once, or set replace_all=true to change every match.",
        parameters: &["path", "old_string", "new_string", "replace_all"],
        required: &["path", "old_string", "new_string"],
    },
    Simple {
        name: "write",
        actions: &[],
        shown: &[],
        description: "Create a file or replace all of its content. Creates missing directories. Read an existing file first; use edit for small changes.",
        parameters: &["path", "content"],
        required: &["path", "content"],
    },
    Simple {
        name: "search",
        actions: &["structure", "text"],
        shown: &["text"],
        description: "Search file contents with a regular expression. Narrow with path or glob.",
        parameters: &["pattern", "path", "glob", "ignore_case"],
        required: &["pattern"],
    },
    Simple {
        name: "shell",
        actions: &["run"],
        shown: &["run"],
        description: "Run a shell command and return its output and exit status. Use it for builds, tests, git and listing files. timeout is in seconds. Set background=true for servers and other long-running commands.",
        parameters: &["command", "cwd", "timeout", "background"],
        required: &["command"],
    },
    Simple {
        name: "tools",
        actions: &["discover", "load", "unload"],
        shown: &["discover", "load"],
        description: "Get more tools. discover: find tools by query. load: add tools by exact names, for the next request.",
        parameters: &["query", "names"],
        required: &["action"],
    },
];

/// Shorten the engine's own definitions in place. `foreign` names tools whose definition Dial does
/// not own. A definition lacking a listed parameter (another edit grammar) is left alone.
pub(super) fn shorten(tools: &mut [Value], foreign: impl Fn(&str) -> bool) {
    // Tag-based edit grammars depend on what the full `read` text says about its output.
    let plain_edit = tools
        .iter()
        .filter(|tool| tool["function"]["name"] == "edit")
        .all(|tool| tool["function"]["parameters"]["properties"]["old_string"].is_object());
    for tool in tools {
        let Some(simple) = tool["function"]["name"]
            .as_str()
            .and_then(|name| SIMPLE.iter().find(|simple| simple.name == name))
        else {
            continue;
        };
        let mut actions: Vec<&str> = tool[PUBLIC_ROUTES]
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
            .map(String::as_str)
            .collect();
        actions.sort_unstable();
        if actions != simple.actions
            || (actions.is_empty() && foreign(simple.name))
            || (simple.name == "read" && !plain_edit)
        {
            continue;
        }
        let full = &tool["function"]["parameters"];
        let mut properties = Map::new();
        if !simple.shown.is_empty() {
            properties.insert(
                "action".into(),
                json!({"type":"string","enum":simple.shown}),
            );
        }
        for key in simple.parameters {
            let property = &full["properties"][*key];
            if property.is_object() {
                properties.insert((*key).into(), property.clone());
            }
        }
        if properties.len() != simple.parameters.len() + usize::from(!simple.shown.is_empty()) {
            continue;
        }
        let short = json!({
            "type": "object",
            "properties": properties,
            "required": simple.required,
            "additionalProperties": false,
        });
        tool[FULL_PARAMETERS] = std::mem::replace(&mut tool["function"]["parameters"], short);
        tool["function"]["description"] = json!(simple.description);
    }
}

#[cfg(test)]
mod tests;
