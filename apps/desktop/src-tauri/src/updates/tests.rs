use super::*;

#[cfg(unix)]
#[test]
fn installer_streams_both_pipes_without_publishing_raw_output_or_masking_failure() {
    let (tx, rx) = std::sync::mpsc::channel();
    let channel = tauri::ipc::Channel::new(move |body| {
        if let tauri::ipc::InvokeResponseBody::Json(json) = body {
            tx.send(serde_json::from_str::<String>(&json).unwrap())
                .unwrap();
        }
        Ok(())
    });
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "echo '[ 42%] Building source'; echo 'private output' >&2; echo 'pulling abc: 25% (1 of 4 MB)' >&2; exit 1"]);
    let result = run_install(&mut command, Duration::from_secs(5), Some(channel), None).unwrap();
    assert!(!result.success);
    assert!(result.stderr.contains("private output"));
    let mut messages: Vec<_> = rx.try_iter().collect();
    messages.sort();
    assert_eq!(
        messages,
        ["Building runtime: 42%", "Pulling layer: 25% (1 of 4 MB)"]
    );
}

#[cfg(unix)]
#[test]
fn cancelling_lets_an_installer_clean_up_and_reports_one_that_could_not() {
    use crate::setups::{CANCELLED, STOPPED};
    let folder = tempfile::tempdir().unwrap();
    let run = |script: &str| {
        let (ready, cleaned) = (folder.path().join("ready"), folder.path().join("cleaned"));
        let _ = std::fs::remove_file(&ready);
        let _ = std::fs::remove_file(&cleaned);
        let cancel = AtomicBool::new(false);
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).current_dir(folder.path());
        let started = std::time::Instant::now();
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !ready.exists() && started.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                cancel.store(true, Ordering::Release);
            });
            run_install(&mut command, Duration::from_secs(30), None, Some(&cancel))
        });
        assert!(started.elapsed() < Duration::from_secs(9), "{result:?}");
        (result, cleaned.exists())
    };
    let wait = "touch ready; while :; do sleep 0.05; done";
    assert_eq!(
        run(&format!("trap 'touch cleaned; exit 1' INT; {wait}")),
        (Err(CANCELLED.into()), true)
    );
    assert_eq!(run(wait), (Err(STOPPED.into()), false));
    // Work that completed anyway is reported as done, not cancelled.
    assert!(
        run(&format!("trap 'exit 0' INT; {wait}"))
            .0
            .unwrap()
            .success
    );

    let mut never = Command::new("/nonexistent/installer");
    let cancelled = AtomicBool::new(true);
    assert_eq!(
        run_install(&mut never, Duration::from_secs(5), None, Some(&cancelled)),
        Err(CANCELLED.into())
    );
}

#[test]
fn install_progress_keeps_split_lines_and_only_reports_public_transfer_data() {
    let mut lines = Lines::default();
    let data = "Checking…\r\nDownloading: 25% (2.0 MiB of 8.0 MiB)\n";
    let mut seen = Vec::new();
    for end in 0..=data.len() {
        lines.visit(&data.as_bytes()[..end], |line| seen.push(line.to_owned()));
    }
    assert_eq!(seen, ["Checking…", "Downloading: 25% (2.0 MiB of 8.0 MiB)"]);
    assert_eq!(install_status(&seen[1]).as_deref(), Some(seen[1].as_str()));
    assert_eq!(
        install_status("  2.0 MiB of 4.0 MiB (50%)").as_deref(),
        Some("Downloading: 2.0 MiB of 4.0 MiB (50%)")
    );
    assert_eq!(
        install_status("pulling abc123: 25% (1 of 4 MB)").as_deref(),
        Some("Pulling layer: 25% (1 of 4 MB)")
    );
    assert_eq!(
        install_status("Downloading https://example.invalid/private").as_deref(),
        Some("Downloading…")
    );
    assert_eq!(
        install_status("[ 42%] Building private/file").as_deref(),
        Some("Building runtime: 42%")
    );
    assert_eq!(install_status("[142%] Building invalid"), None);
    assert_eq!(
        install_status("pulling abc: 25% (private of 4 MB)").as_deref(),
        Some("Pulling model layers…")
    );
    assert_eq!(install_status("$ installer --flag 22 MB"), None);
}

fn ran(success: bool, stdout: &str, stderr: &str) -> Result<RunOutput, String> {
    Ok(RunOutput {
        success,
        stdout: stdout.into(),
        stderr: stderr.into(),
    })
}

#[test]
fn a_check_answer_is_read_and_unknown_fields_are_ignored() {
    let json = r#"{"current":"0.3.10","latest":"0.3.11","update_available":true,
        "installation":"installer","method":"release","can_update":true,
        "update_command":"dial update","error":null,"added_later":1}"#;
    let EngineUpdateView::Checked { status } = parse_check(ran(true, json, "")) else {
        panic!("not checked");
    };
    assert_eq!(status.latest.as_deref(), Some("0.3.11"));
    assert!(status.update_available && status.can_update);
    assert_eq!(status.method, "release");

    // A field the engine has not announced yet defaults.
    let EngineUpdateView::Checked { status } =
        parse_check(ran(true, r#"{"current":"0.3.10"}"#, ""))
    else {
        panic!("not checked");
    };
    assert!(!status.update_available && status.latest.is_none());
}

#[test]
fn engines_before_update_checks_are_offered_an_update() {
    let stderr = "error: unexpected argument '--check' found\n\nUsage: dial update [OPTIONS]";
    assert!(matches!(
        parse_check(ran(false, "", stderr)),
        EngineUpdateView::Unsupported { .. }
    ));
}

#[test]
fn a_missing_engine_and_a_broken_answer_are_told_apart() {
    assert!(matches!(
        parse_check(Err(
            "could not start \"dial\": No such file or directory".into()
        )),
        EngineUpdateView::Missing { .. }
    ));
    for error in [
        "could not read dial update output",
        "dial did not finish within 30s",
    ] {
        assert!(matches!(
            parse_check(Err(error.into())),
            EngineUpdateView::Failed { .. }
        ));
    }
    for error in [
        "could not start dial.exe: %1 is not a valid Win32 application. (os error 193)",
        "could not start dial.exe: (os error 216)",
        "could not start dial: Permission denied (os error 13)",
        "could not start dial: Exec format error (os error 8)",
    ] {
        assert_eq!(classify_failure(error), EngineProblem::Unlaunchable);
        assert_eq!(
            parse_check(Err(error.into())),
            EngineUpdateView::Unlaunchable {
                error: error.into()
            }
        );
    }
    assert!(matches!(
        parse_check(ran(true, "not json", "")),
        EngineUpdateView::Failed { .. }
    ));
    let EngineUpdateView::Failed { error } = parse_check(ran(false, "", "boom")) else {
        panic!("not failed");
    };
    assert_eq!(error, "boom");
}

#[test]
fn connect_failures_name_their_fix() {
    assert_eq!(
        classify_failure("could not start dial: No such file or directory (os error 2)"),
        EngineProblem::Missing
    );
    assert_eq!(
        classify_failure(
            "could not start dial.exe: The system cannot find the file specified. (os error 2)"
        ),
        EngineProblem::Missing
    );
    assert_eq!(
        classify_failure("handshake failed: engine serves protocol [3]; client implements [1, 2]"),
        EngineProblem::Incompatible
    );
    assert_eq!(
        classify_failure("handshake failed: engine exited before `ready`"),
        EngineProblem::Other
    );
}

#[test]
fn launch_refusals_the_system_names_get_a_next_step() {
    let hint = |error, windows| failure_hint(error, windows).unwrap_or_default();
    assert!(hint("could not start dial.exe: An Application Control policy has blocked this file. (os error 4551)", true).contains("Smart App Control"));
    assert!(
        hint(
            "could not start dial.exe: %1 is not a valid Win32 application. (os error 193)",
            true
        )
        .contains("different kind of computer")
    );
    assert!(
        hint(
            "could not start dial: Exec format error (os error 8)",
            false
        )
        .contains("different kind of computer")
    );
    assert!(
        hint(
            "could not start dial: Bad CPU type in executable (os error 86)",
            false
        )
        .contains("different kind of computer")
    );
    assert!(
        hint(
            "could not start dial.exe: The requested operation requires elevation. (os error 740)",
            true
        )
        .contains("administrator")
    );
    assert!(
        hint(
            "could not start dial: Permission denied (os error 13)",
            false
        )
        .contains("refused to run")
    );
    assert!(
        hint(
            "could not start dial.exe: Access is denied. (os error 5)",
            true
        )
        .contains("refused to run")
    );
    // The same numbers mean other things on the other platform, and on a running engine.
    assert_eq!(
        failure_hint(
            "could not start dial: Input/output error (os error 5)",
            false
        ),
        None
    );
    assert_eq!(
        failure_hint(
            "could not start dial.exe: The data is invalid. (os error 13)",
            true
        ),
        None
    );
    assert_eq!(
        failure_hint("handshake failed: Permission denied (os error 13)", false),
        None
    );
    assert_eq!(
        failure_hint(
            "could not start dial: No such file or directory (os error 2)",
            false
        ),
        None
    );
}

#[test]
fn the_installer_is_the_signed_release_installer_for_each_platform() {
    let (program, args) = install_command(false);
    assert_eq!(program, "sh");
    assert_eq!(
        args,
        ["-c", "curl -fsSL https://dial.rootatlas.dev/install | sh"]
    );
    let (program, args) = install_command(true);
    assert_eq!(program, "powershell");
    assert_eq!(
        args.last().copied(),
        Some("irm https://dial.rootatlas.dev/install | iex")
    );
}

#[test]
fn desktop_install_selects_only_its_own_completed_binary() {
    use crate::launcher::{DIAL_NAME, desktop_engine};
    let root = tempfile::tempdir().unwrap();
    let external = root.path().join(DIAL_NAME);
    std::fs::write(&external, b"existing").unwrap();
    let (installed, _) = install_separate(root.path(), |dir| {
        std::fs::write(dir.join(DIAL_NAME), b"release").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.join(DIAL_NAME), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        Ok("installed".into())
    })
    .unwrap();
    assert_eq!(desktop_engine(root.path()), Some(installed.clone()));
    // A failed command and a successful command that didn't install here must leave the selection alone.
    for outcome in [
        Err("interrupted".to_owned()),
        Ok("nothing installed".to_owned()),
    ] {
        assert!(install_separate(root.path(), |_| outcome).is_err());
        assert_eq!(desktop_engine(root.path()), Some(installed.clone()));
    }
    #[cfg(unix)]
    {
        assert!(
            install_separate(root.path(), |dir| {
                std::fs::write(dir.join(DIAL_NAME), b"not executable").unwrap();
                Ok("installed".into())
            })
            .is_err()
        );
        assert_eq!(desktop_engine(root.path()), Some(installed));
    }
    assert_eq!(std::fs::read(external).unwrap(), b"existing");
}

#[test]
fn long_output_keeps_whole_last_lines() {
    assert_eq!(last_lines("  short \n", 100), "short");
    let text = "first line\nsecond line\nthird";
    assert_eq!(last_lines(text, 14), "third");
    assert_eq!(last_lines("ééééé\nlast", 7), "last");
}

#[cfg(unix)]
#[test]
fn bounded_runs_capture_both_streams_and_stop_at_the_deadline() {
    let out = run_bounded(
        Command::new("sh").args(["-c", "echo out; echo err >&2; exit 3"]),
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(
        (out.success, out.stdout.trim(), out.stderr.trim()),
        (false, "out", "err")
    );
    let error = run_bounded(
        Command::new("sh").args(["-c", "sleep 5"]),
        Duration::from_millis(200),
    )
    .unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    assert!(
        run_bounded(
            &mut Command::new("/nonexistent/dial"),
            Duration::from_secs(1)
        )
        .unwrap_err()
        .starts_with("could not start")
    );
}

#[test]
fn only_a_configured_public_key_enables_app_updates() {
    let config = |value: serde_json::Value| updater_configured(Some(&value));
    assert!(config(serde_json::json!({ "pubkey": "dW50cnVzdGVk" })));
    assert!(!config(serde_json::json!({ "pubkey": "" })));
    assert!(!config(serde_json::json!({ "pubkey": "  " })));
    assert!(!config(serde_json::json!({ "endpoints": [] })));
    assert!(!updater_configured(None));
}
