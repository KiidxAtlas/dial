//! Which native tools do the same kind of work. Consumers that reason about a kind of tool ask
//! here, so a new member is added once. A consumer whose policy covers other tools as well names
//! those extras beside the call; its exception stays visible and local.
//!
//! Names are native owners: grouped calls are decoded to them before dispatch. Membership says
//! what a tool does and grants nothing; approval, scheduling and effects keep their own owners.
use serde_json::Value;

/// Writes new content the model supplied to files it names.
pub fn is_file_edit(name: &str) -> bool {
    matches!(name, "write" | "edit" | "ast_edit")
}

/// Finds workspace files by name or text. `path` accepts several roots separated by `;`.
pub fn is_file_search(name: &str) -> bool {
    matches!(name, "grep" | "glob" | "find")
}

/// Whether this call changes files it names through a checkpointed owner: every
/// [`is_file_edit`] tool, a revert, or a notebook action other than `read`.
pub fn changes_named_files(name: &str, args: &Value) -> bool {
    match name {
        "revert_edit" => true,
        "notebook" => args["action"].as_str() != Some("read"),
        _ => is_file_edit(name),
    }
}

#[cfg(test)]
mod tests;
