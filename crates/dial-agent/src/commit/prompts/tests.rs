use super::*;
use serde_json::json;

#[test]
fn sections_appear_only_when_they_have_a_value() {
    let empty = render_commit_prompt(&json!({}));
    assert!(!empty.system.is_empty());
    assert!(!empty.system.contains("{{") && !empty.user.contains("{{"));
    for name in [
        "project_context",
        "common_scopes",
        "recent_commits",
        "commit_types",
        "user_context",
    ] {
        assert!(!empty.user.contains(name), "{name}: {}", empty.user);
    }

    let full = render_commit_prompt(&json!({
        "types_description": "feat: new",
        "common_scopes": "cli",
        "diff": "+x && y<z",
    }));
    assert!(
        full.user
            .contains("<commit_types>\nfeat: new\n</commit_types>")
    );
    assert!(full.user.contains("<common_scopes>\ncli\n</common_scopes>"));
    assert!(full.user.contains("+x && y<z"), "values are not escaped");
}
