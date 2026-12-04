use dial_client::Launch;
use dial_desktop::engine::{Engine, ForkBefore};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

/// Run with an isolated temporary HOME and DIAL_TEST_ROOT; needs an installed Dial.
#[test]
#[ignore = "requires isolated Dial installation and scratch project"]
fn branch_preserves_source_and_files() {
    let root = std::path::PathBuf::from(std::env::var_os("DIAL_TEST_ROOT").unwrap());
    let marker = root.join("marker");
    std::fs::write(&marker, "current bytes").unwrap();
    let launch = Launch::new("dial")
        .args(["--model", "test", "--endpoint", "http://127.0.0.1:1/v1"])
        .current_dir(&root);
    let wait = Duration::from_secs(30);
    let original = Engine::spawn(launch.clone(), Arc::new(|| {}));
    let state = original
        .rpc("state", json!({}))
        .unwrap()
        .recv_timeout(wait)
        .unwrap()
        .unwrap();
    let source = state["session_id"].as_str().unwrap().to_owned();
    original
        .rpc(
            "seed_context",
            json!({"messages":["continue","middle","continue","later"]}),
        )
        .unwrap()
        .recv_timeout(wait)
        .unwrap()
        .unwrap();
    let result = original
        .fork_before(ForkBefore {
            workspace_root: state["workspace"]["root"].as_str().unwrap().to_owned(),
            session_id: source.clone(),
            prompt: "continue".into(),
            occurrence: 2,
            matches: 2,
        })
        .unwrap()
        .recv_timeout(wait)
        .unwrap()
        .unwrap();
    let id = ForkBefore::copied_session(&source, &result).unwrap();
    assert_ne!(id, source);
    let rpc = |method, params| {
        original
            .rpc(method, params)
            .unwrap()
            .recv_timeout(wait)
            .unwrap()
            .unwrap()
    };
    assert_eq!(rpc("state", json!({}))["session_id"], source);
    assert_eq!(
        rpc("list_sessions", json!({"include_empty":true}))["total"],
        2
    );
    let history = |page: serde_json::Value| {
        page["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "user")
            .map(|m| m["content"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        history(rpc("session_messages", json!({"session_id":id}))),
        vec![json!("continue"), json!("middle")]
    );
    assert_eq!(
        history(rpc("messages_page", json!({}))),
        vec![
            json!("continue"),
            json!("middle"),
            json!("continue"),
            json!("later")
        ]
    );
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "current bytes");
}
