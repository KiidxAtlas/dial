use super::*;
use serde_json::json;

#[test]
fn families_do_not_overlap_and_exclude_shell_and_extensions() {
    for name in ["write", "edit", "ast_edit"] {
        assert!(is_file_edit(name) && !is_file_search(name), "{name}");
    }
    for name in ["grep", "glob", "find"] {
        assert!(is_file_search(name) && !is_file_edit(name), "{name}");
    }
    for name in ["bash", "read", "mcp__files__edit", "Edit", ""] {
        assert!(!is_file_edit(name) && !is_file_search(name), "{name}");
    }
}

#[test]
fn named_file_changes_include_reverts_and_only_mutating_notebook_actions() {
    for name in ["write", "edit", "ast_edit", "revert_edit"] {
        assert!(changes_named_files(name, &json!({"path": "a"})), "{name}");
    }
    for action in ["edit", "insert", "delete", "move"] {
        assert!(
            changes_named_files("notebook", &json!({"action": action})),
            "{action}"
        );
    }
    // A notebook call without a readable action is treated as a change, never as a read.
    assert!(changes_named_files("notebook", &json!({})));
    assert!(!changes_named_files("notebook", &json!({"action": "read"})));
    for name in ["read", "bash", "grep", "web_fetch"] {
        assert!(!changes_named_files(name, &json!({"path": "a"})), "{name}");
    }
}
