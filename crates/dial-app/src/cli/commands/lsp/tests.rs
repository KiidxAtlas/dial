use super::*;

#[test]
fn status_is_model_free_and_effectful_actions_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let ws = Workspace::new(root.path()).unwrap();
    let config = Config::default();
    let text = query(&ws, &config, &json!({"action":"status", "path":"main.rs"})).unwrap();
    let status: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(status["starts_servers"], false);
    for action in [
        "reload",
        "request",
        "rename",
        "format",
        "execute_command",
        "code_action_apply",
    ] {
        assert!(
            query(&ws, &config, &json!({"action":action})).is_err(),
            "{action}"
        );
    }
}

#[test]
fn status_says_which_servers_a_file_uses() {
    for (candidates, path, expected) in [
        (json!(null), None, "dial lsp status <path>"),
        (
            json!(["rust-analyzer", "x"]),
            Some("a.rs"),
            "a.rs uses rust-analyzer, x.",
        ),
        (json!([]), Some("a.zz"), "No language server handles a.zz."),
        (json!({"error": "outside"}), Some("../a"), "outside"),
    ] {
        let text = status_text(&json!({"candidates": candidates}), path);
        assert!(text.contains(expected), "{text}");
    }
}
