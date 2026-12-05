use super::*;
use serde_json::json;

#[test]
fn absent_or_null_returns_none() {
    assert_eq!(parse(&json!({"text": "hi"})).unwrap(), None);
    assert_eq!(
        parse(&json!({"text": "hi", "client_context": null})).unwrap(),
        None
    );
    assert_eq!(
        parse(&json!({"text": "hi", "client_context": {}})).unwrap(),
        None
    );
}

#[test]
fn parses_full_client_context() {
    let parsed = parse(&json!({
        "client_context": {
            "voice_mode": true,
            "collab_mode": true,
            "active_panel": "changes",
            "active_file": {
                "path": "src/App.vue",
                "lines": [12, 30],
                "selection": "const x = 1;",
                "dirty": true
            },
            "browser": {
                "url": "http://localhost:1420/settings",
                "title": "Settings",
                "visible": true
            }
        }
    }))
    .unwrap()
    .unwrap();
    assert!(parsed.voice_mode);
    assert!(parsed.collab_mode);
    assert_eq!(parsed.active_panel.as_deref(), Some("changes"));
    let file = parsed.active_file.unwrap();
    assert_eq!(file.path, "src/App.vue");
    assert_eq!(file.lines, Some((12, 30)));
    assert_eq!(file.selection.as_deref(), Some("const x = 1;"));
    assert_eq!(file.dirty, Some(true));
    let browser = parsed.browser.unwrap();
    assert_eq!(browser.url, "http://localhost:1420/settings");
    assert_eq!(browser.title.as_deref(), Some("Settings"));
    assert_eq!(browser.visible, Some(true));
}

#[test]
fn rejects_invalid_fields_and_oversize_values() {
    assert!(parse(&json!({"client_context": "bad"})).is_err());
    assert!(parse(&json!({"client_context": {"voice_mode": "yes"}})).is_err());
    assert!(parse(&json!({"client_context": {"collab_mode": "yes"}})).is_err());
    assert!(parse(&json!({"client_context": {"active_file": {"path": ""}}})).is_err());
    assert!(
        parse(&json!({"client_context": {"active_file": {"path": "a.rs", "lines": [5, 2]}}}))
            .is_err()
    );
    let big = "x".repeat(MAX_SELECTION_BYTES + 1);
    assert!(
        parse(&json!({"client_context": {"active_file": {"path": "a.rs", "selection": big}}}))
            .is_err()
    );
    assert!(
        parse(&json!({"client_context": {"browser": {"url": "http://x", "visible": "yes"}}}))
            .is_err()
    );
}
