use super::*;
use crate::args::{Cli, Command};
use clap::Parser;

#[test]
fn doctor_accepts_json_with_and_without_all_and_conflicts_with_fix() {
    let parsed = Cli::try_parse_from(["dial", "doctor", "--all", "--json"]).unwrap();
    assert!(matches!(
        parsed.command,
        Some(Command::Doctor {
            fix: None,
            yes: false,
            all: true,
            json: true,
            ..
        })
    ));
    assert!(Cli::try_parse_from(["dial", "doctor", "--fix", "bun", "--json"]).is_err());
    assert!(Cli::try_parse_from(["dial", "doctor", "--report", "--json"]).is_ok());
    for other in [&["--all"][..], &["--fix", "bun"]] {
        let args = ["dial", "doctor", "--report"].iter().chain(other);
        assert!(Cli::try_parse_from(args).is_err(), "{other:?}");
    }
}

#[test]
fn doctor_json_emits_typed_capabilities_and_notes() {
    let dir = tempfile::tempdir().unwrap();
    let env = dial::setup::deps::Env::current(dir.path());
    let debugger = dial::tools::code::dap::ProjectDebugger {
        adapter: "dlv".into(),
        file_types: vec![".go".into()],
        installed: false,
        setup_id: Some("dlv".into()),
        fix: "Set up dlv".into(),
    };
    let rows = [debugger];
    let full = doctor_json(&env, true, "Memory: local\n", &rows);
    assert_eq!(
        full["debuggers"],
        serde_json::json!([{"adapter": "dlv", "fileTypes": [".go"], "installed": false, "setupId": "dlv", "fix": "Set up dlv"}])
    );
    assert!(debugger_lines(&rows).contains("dlv (.go): Not set up. Set up dlv"));
    assert!(debugger_lines(&[]).is_empty());
    let caps = full["capabilities"].as_array().unwrap();
    assert!(!caps.is_empty());
    for cap in caps {
        assert!(cap["id"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(cap["name"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(cap["installed"].is_boolean());
        assert!(cap["setupBlocker"].is_string());
        if cap["installed"] == true {
            assert!(cap["path"].as_str().is_some());
        } else {
            assert!(cap["path"].is_null());
        }
    }
    let notes = full["notes"].as_array().unwrap();
    assert!(notes.iter().any(|n| n == "Memory: local"), "{notes:?}");
}

#[test]
fn choosing_an_executable_needs_a_capability_and_no_other_action() {
    let accepts =
        |args: &[&str]| Cli::try_parse_from(["dial", "doctor"].iter().chain(args)).is_ok();
    assert!(accepts(&[
        "--fix",
        "llama-cpp",
        "--use",
        "/opt/llama-server"
    ]));
    assert!(accepts(&["--fix", "llama-cpp", "--use-default"]));
    for refused in [
        &["--use", "/opt/llama-server"][..],
        &["--use-default"],
        &["--fix", "llama-cpp", "--use", "/opt/a", "--use-default"],
        &["--fix", "llama-cpp", "--use", "/opt/a", "--yes"],
        &["--fix", "llama-cpp", "--use-default", "--yes"],
        &["--fix", "llama-cpp", "--use"],
    ] {
        assert!(!accepts(refused), "{refused:?}");
    }
}

#[test]
fn an_executable_that_cannot_be_used_fails() {
    let root = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let layout =
        dial::config::paths::Layout::with_user_dir(root.path(), operator.path().to_owned())
            .unwrap();
    let missing = root.path().join("no-such-server");
    let error = choose_executable(&layout, "llama-cpp", Some(&missing)).unwrap_err();
    assert!(
        format!("{error:#}").contains("not an executable file"),
        "{error:#}"
    );
    // Bun is installed by Dial but is not a local model server.
    let error = choose_executable(&layout, "bun", Some(&missing)).unwrap_err();
    assert!(format!("{error:#}").contains("does not take"), "{error:#}");
    choose_executable(&layout, "llama-cpp", None).unwrap();
}

#[test]
fn doctor_fix_with_unknown_capability_fails_instead_of_exiting_zero() {
    let root = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let layout =
        dial::config::paths::Layout::with_user_dir(root.path(), operator.path().to_owned())
            .unwrap();
    let cli = Cli::try_parse_from(["dial", "doctor"]).unwrap();
    let unknown = Some("no-such-capability".to_owned());
    for yes in [false, true] {
        let error = run(&cli, &layout, &unknown, yes, false, false)
            .expect_err("an unknown capability is a failure");
        assert!(
            format!("{error:#}").contains("no-such-capability"),
            "{error:#}"
        );
    }
}
