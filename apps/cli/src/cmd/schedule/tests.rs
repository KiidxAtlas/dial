use super::*;
use crate::args::{Cli, Command};
use clap::Parser;
use dial::config::paths::Layout;
use dial::schedule::Store;

fn log_command(id: &str) -> (Cli, ScheduleCommand) {
    let mut cli = Cli::try_parse_from(["dial", "schedule", "log", id]).unwrap();
    let Some(Command::Schedule {
        action: Some(action),
        ..
    }) = cli.command.take()
    else {
        panic!("expected a schedule command");
    };
    (cli, action)
}

#[test]
fn log_rejects_ids_that_are_not_file_name_safe() {
    let root = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(root.path(), operator.path().to_owned()).unwrap();
    for bad in ["../escape", "a/b", ""] {
        let (cli, action) = log_command(bad);
        assert!(run(&cli, &layout, &action).is_err(), "{bad:?}");
    }
}

#[test]
fn log_reports_a_missing_log_as_no_runs_and_propagates_other_read_errors() {
    let root = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(root.path(), operator.path().to_owned()).unwrap();

    let (cli, action) = log_command("nightly");
    run(&cli, &layout, &action).expect("a missing log is not an error");

    // A log path that exists but cannot be read as a file is a real failure, not "no runs".
    let store = Store::new(&layout).unwrap();
    let path = store.log_path("nightly");
    std::fs::create_dir_all(&path).unwrap();
    let (cli, action) = log_command("nightly");
    assert!(run(&cli, &layout, &action).is_err());
}

fn add(layout: &Layout, flags: &[&str]) -> Result<()> {
    let mut argv = vec![
        "dial",
        "schedule",
        "add",
        "Summarize changes",
        "--every",
        "1h",
    ];
    argv.extend_from_slice(flags);
    let mut cli = Cli::try_parse_from(argv).unwrap();
    let Some(Command::Schedule {
        action: Some(action),
        ..
    }) = cli.command.take()
    else {
        panic!("expected a schedule command");
    };
    run(&cli, layout, &action)
}

#[test]
fn add_stores_the_requested_approval_and_refuses_modes_a_scheduled_run_cannot_honour() {
    let root = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(root.path(), operator.path().to_owned()).unwrap();
    let store = Store::new(&layout).unwrap();

    // Conflicting flags and policies that need someone to answer prompts save nothing.
    for flags in [
        &["--yes", "--approval", "readonly"][..],
        &["--approval", "ask"],
        &["--approval", "write"],
        &["--approval", "yolo"],
        &["--approval-mode", "always-ask"],
        &["--approval-mode", "write"],
    ] {
        assert!(add(&layout, flags).is_err(), "{flags:?}");
        assert!(store.load().unwrap().is_empty(), "{flags:?}");
    }
    let error = add(&layout, &["--approval-mode", "always-ask"]).unwrap_err();
    assert!(
        error.to_string().contains("--approval-mode always-ask"),
        "{error}"
    );

    // An explicit `auto` is stored, not replaced by the read-only default.
    for (flags, approval) in [
        (&[][..], "readonly"),
        (&["--approval", "readonly"], "readonly"),
        (&["--yes"], "auto"),
        (&["--approval", "auto"], "auto"),
        (&["--approval-mode", "yolo"], "auto"),
        (&["--yes", "--approval", "auto"], "auto"),
    ] {
        add(&layout, flags).unwrap_or_else(|error| panic!("{flags:?}: {error:#}"));
        let saved = store.load().unwrap();
        assert_eq!(saved.last().unwrap().approval, approval, "{flags:?}");
    }
}
