use super::ToolOutput;
use crate::agent::Agent;
use crate::agent::run::settlement::written_images;
use crate::config::types::{Config, Version};
use crate::llm::provider::{Backend, ProviderKind};
use std::path::PathBuf;

fn agent<'a>(config: &'a Config, workspace: &std::path::Path) -> Agent<'a> {
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    Agent::hermetic(config, backend, &version, workspace, None, None).unwrap()
}

#[test]
fn only_manageable_shell_checks_get_an_earlier_implicit_handoff() {
    use serde_json::json;

    let mut shell = Config::default().shell;
    let check = json!({"check": true});
    for (label, name, args, foreground, jobs, expected) in [
        ("check", "bash", check.clone(), false, true, 30),
        ("build", "bash", json!({}), false, true, 300),
        ("other tool", "eval", check.clone(), false, true, 300),
        ("no jobs", "bash", check.clone(), false, false, 300),
        ("verification", "bash", check.clone(), true, true, 0),
        (
            "explicit foreground",
            "bash",
            json!({"check": true, "background": false}),
            false,
            true,
            300,
        ),
        (
            "hard timeout",
            "bash",
            json!({"check": true, "timeout": 60}),
            false,
            true,
            300,
        ),
    ] {
        assert_eq!(
            super::auto_background_secs(&shell, name, &args, foreground, || jobs),
            expected,
            "{label}"
        );
    }
    for (timeout, configured, expected) in [(10, 0, 10), (0, 0, 0), (300, 90, 90), (300, 5, 5)] {
        shell.bash_timeout_secs = timeout;
        shell.auto_background_secs = configured;
        assert_eq!(
            super::auto_background_secs(&shell, "bash", &check, false, || true),
            expected,
            "timeout={timeout} configured={configured}"
        );
    }
}

#[test]
fn every_image_the_tool_wrote_inside_the_workspace_is_previewed_in_order() {
    let config = Config::default();
    let dir = tempfile::tempdir().unwrap();
    let agent = agent(&config, dir.path());
    let root = agent.workspace().root().to_path_buf();
    let outside = tempfile::tempdir().unwrap();
    let output = ToolOutput::ok("wrote".to_owned()).with_changes([
        root.join("art/fox.png"),
        root.join("notes.txt"),
        outside.path().join("elsewhere.png"),
        root.join("art/fox-2.png"),
    ]);
    assert_eq!(
        written_images(agent.workspace(), &output, Some("art/fox.png")),
        [PathBuf::from("art/fox.png"), PathBuf::from("art/fox-2.png")]
    );
    // An output without recorded changes falls back to the requested file.
    assert_eq!(
        written_images(
            agent.workspace(),
            &ToolOutput::ok("wrote".to_owned()),
            Some("fox.png")
        ),
        [PathBuf::from("fox.png")]
    );
    assert!(
        written_images(agent.workspace(), &ToolOutput::ok("wrote".to_owned()), None).is_empty()
    );
}
