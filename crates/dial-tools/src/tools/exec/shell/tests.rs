use super::*;

#[test]
fn background_output_note_flags_file_redirects_and_fixed_sleeps_only() {
    let build = "cd /tmp/h; (make -j4 > /tmp/build.log 2>&1; echo done >> /tmp/build.log) & sleep 90; tail -5 /tmp/build.log";
    let note = background_output_note(build).unwrap();
    assert!(note.contains("`/tmp/build.log`"), "{note}");
    assert_eq!(note.matches("/tmp/build.log").count(), 1, "{note}");
    assert!(note.contains("`sleep 90`"), "{note}");
    for quiet in [
        "python3 server.py",
        "make test 2>&1",
        "make 2>/dev/null >/dev/null",
        "server >&2",
        "sleep 30",
        "make && sleep 30",
        "python3 - <<'EOF'\nif a > b: print(1)\nEOF",
        "echo 'a > b'",
        "echo 'a & sleep 90'",
        "make > '/dev/null' 2>&1",
        "python3 server.py & sleep 2",
    ] {
        assert_eq!(background_output_note(quiet), None, "{quiet}");
    }
    for (command, target) in [
        (r#"make > "$TMPDIR/x.log" 2>&1"#, "`$TMPDIR/x.log`"),
        ("make >> 'my logs/a>b.log' 2>&1; true", "`my logs/a>b.log`"),
        (r#"(make > "$TMPDIR"/x.log)"#, "`$TMPDIR/x.log`"),
    ] {
        let note = background_output_note(command).unwrap();
        assert!(
            note.starts_with(&format!("It writes output to {target};")),
            "{command}: {note}"
        );
    }
    let plain = background_output_note("./run > out.txt").unwrap();
    assert!(
        plain.contains("`out.txt`") && !plain.contains("sleep"),
        "{plain}"
    );
}

#[test]
fn directory_delta_reports_disappearing_and_shrinking_sources() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("main.db-wal"), b"original WAL").unwrap();
    fs::write(dir.path().join("input"), b"input bytes").unwrap();
    let before = directory_entries(dir.path());
    fs::remove_file(dir.path().join("main.db-wal")).unwrap();
    fs::write(dir.path().join("input"), b"x").unwrap();
    let note = created_entries_note(&ws, before.as_ref(), dir.path(), true).unwrap();
    assert!(note.contains("main.db-wal disappeared"), "{note}");
    assert!(note.contains("input shrank"), "{note}");
    assert!(note.len() <= 260, "oversized cleanup receipt: {note}");
    // Recovery must depend on the preservation notice and promise byte-exact recovery,
    // without prescribing a tool that might not be offered on this route.
    assert!(
        note.contains(
            "Restore exact input bytes only from artifacts named by input_evidence_changed"
        ),
        "{note}"
    );
    assert!(note.contains("Otherwise no Dial copy"), "{note}");
    assert!(!note.contains("inspect retained input artifacts"), "{note}");
}

#[test]
fn captured_output_is_cut_at_line_boundaries_and_names_the_omitted_lines() {
    let mut capture = Capture::new();
    let mut expected = String::new();
    for line in 1..=4000 {
        let text = format!("line {line} of the output\n");
        capture.push(text.as_bytes());
        expected.push_str(&text);
    }
    let text = capture.finish();
    let (head, rest) = text.split_once("\n[... ").unwrap();
    let (notice, tail) = rest.split_once(" ...]\n").unwrap();
    let number = |line: &str| line.split(' ').nth(1).unwrap().parse::<usize>().unwrap();
    let last_shown = number(head.lines().last().unwrap());
    let first_resumed = number(tail.lines().next().unwrap());
    // Both sides are whole lines of the original, and the notice names exactly the gap.
    assert!(expected.starts_with(&format!("{head}\n")), "{head}");
    assert!(expected.ends_with(tail), "{tail}");
    assert!(
        notice.ends_with(&format!("(lines {}-{})", last_shown + 1, first_resumed - 1)),
        "{notice}"
    );
    let omitted: usize = notice.split(' ').next().unwrap().parse().unwrap();
    assert_eq!(omitted, expected.len() - head.len() - 1 - tail.len());

    // One line longer than the slack is still cut by bytes and reported as a single line.
    let mut capture = Capture::new();
    capture.push(&vec![b'x'; BASH_HEAD + 4 * BASH_TAIL]);
    let text = capture.finish();
    assert!(
        text.contains("bytes of output omitted (line 1) ...]"),
        "{}",
        &text[BASH_HEAD..BASH_HEAD + 80]
    );
}
#[cfg(target_os = "macos")]
use crate::tools::execute;
use crate::tools::testkit::*;
use serde_json::json;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
#[cfg(target_os = "macos")]
fn sandboxed() -> bool {
    super::super::sandbox::require_for_test()
}

fn bash(ws: &Workspace, command: &str) -> ToolOutput {
    run(ws, "bash", json!({"command": command}))
}

#[test]
fn expected_exit_codes_preserve_raw_status_and_real_errors() {
    let (_dir, base) = workspace();
    let base = base.without_sandbox();
    let cancel = AtomicBool::new(false);
    // Child-host execution requires the real Dial binary; covered in shell_sessions integration.
    for (name, backend) in unsandboxed_backends() {
        let ws = base.clone().with_shell_backend(backend);
        fs::write(ws.root().join("empty.txt"), "").unwrap();
        for (command, codes, error, code) in [
            ("grep needle empty.txt", json!([0, 1]), false, 1),
            ("grep needle missing.txt", json!([0, 1]), true, 2),
            ("exit 3", json!([0, 1]), true, 3),
            ("exit 0", json!([1]), true, 0),
        ] {
            let out = bash_tool_streaming(
                &ws,
                &json!({"command": command, "expected_exit_codes": codes}),
                10,
                &|_| {},
                &cancel,
            )
            .unwrap();
            assert_eq!(out.is_error, error, "{name}: {command}: {}", out.text);
            assert_eq!(
                out.execution.process.as_ref().unwrap().exit_code,
                Some(code),
                "{name}: {command}: {}",
                out.text
            );
            if code == 1 {
                assert!(
                    out.text.contains("accepted command result"),
                    "{name}: {}",
                    out.text
                );
                assert!(
                    out.text.contains("no lines matched"),
                    "{name}: {}",
                    out.text
                );
            }
            assert_eq!(out.data.as_ref().unwrap()["expected_exit_codes"], codes);
        }
        let default = launch(&ws, "exit 1", &cancel);
        assert!(
            default.is_error,
            "defaults must not change: {}",
            default.text
        );
    }
}

#[cfg(not(windows))]
#[test]
fn failed_script_lookup_gets_recovery_hint_without_changing_exit_status() {
    use crate::config::tools::bash_interceptor::BashInterceptorConfig;
    let (_dir, base) = workspace();
    let ws = base
        .without_sandbox()
        .with_shell_backend(ShellBackend::System)
        .with_bash_interceptor(BashInterceptorConfig::default(), vec!["glob".into()]);
    let command = "ls -la && cat job.json 2>/dev/null | head -60; ls *.sh 2>/dev/null && cat *.sh";
    fs::write(ws.root().join("job.json"), "{}\n").unwrap();
    let out = bash_tool(&ws, &json!({"command":command}), 10).unwrap();
    assert!(out.is_error, "{}", out.text);
    // BSD and GNU ls return different codes for a missing operand. Compare with
    // uninstrumented bash to ensure the recovery hint preserves the raw status.
    let raw = std::process::Command::new("/bin/bash")
        .args(["--noprofile", "--norc", "-c", command])
        .env_remove("BASH_ENV")
        .current_dir(ws.root())
        .output()
        .unwrap();
    assert!(!raw.status.success());
    assert_eq!(
        out.execution.process.as_ref().unwrap().exit_code,
        raw.status.code()
    );
    assert!(out.text.contains("use `search.paths`"), "{}", out.text);
    assert!(!out.text.contains("only hides lines"), "{}", out.text);
    let mut diagnostic = out;
    strip_advisory_hint(&ws, command, &mut diagnostic);
    assert!(
        !diagnostic.text.contains("use `search.paths`"),
        "{}",
        diagnostic.text
    );
    let paths = run(&ws, "glob", json!({"pattern":"*.sh"}));
    assert!(
        !paths.is_error && paths.text.contains("no matches"),
        "{}",
        paths.text
    );

    let checked = bash_tool(&ws, &json!({"command":command,"check":true}), 10).unwrap();
    assert!(checked.is_error, "{}", checked.text);
    assert!(
        !checked.text.contains("use `search.paths`"),
        "{}",
        checked.text
    );

    fs::write(ws.root().join("ok.sh"), "# script\n").unwrap();
    let out = bash_tool(&ws, &json!({"command":command}), 10).unwrap();
    assert!(!out.is_error, "{}", out.text);
    assert!(!out.text.contains("use `search.paths`"), "{}", out.text);
}

#[test]
fn predicate_distinguishes_exit_one_from_a_malformed_script() {
    let (_dir, base) = workspace();
    let base = base.without_sandbox();
    for (name, backend) in unsandboxed_backends() {
        let ws = base.clone().with_shell_backend(backend);
        for (script, status) in [("exit 1", Some(1)), ("if 'unterminated", None)] {
            let output =
                run_loop_predicate(&ws, script, 10, &|_| {}, &AtomicBool::new(false)).unwrap();
            let observed = (!output.is_error)
                .then_some(output.execution.process)
                .flatten()
                .and_then(|process| process.exit_code);
            assert_eq!(observed, status, "{name}: {}", output.text);
        }
    }
}

#[test]
fn expected_exit_codes_refuse_invalid_or_check_and_background_requests_before_launch() {
    let (_dir, ws) = workspace();
    let ws = ws.without_sandbox();
    for extra in [
        json!({"expected_exit_codes": []}),
        json!({"expected_exit_codes": [256]}),
        json!({"expected_exit_codes": [-1]}),
        json!({"expected_exit_codes": [true]}),
        json!({"expected_exit_codes": "0,1"}),
        json!({"expected_exit_codes": [0, 1], "check": true}),
        json!({"expected_exit_codes": [0, 1], "background": true}),
        json!({"expected_exit_codes": [0, 1], "pty": true}),
        json!({"expected_exit_codes": [0, 1], "trace": true}),
        json!({"idle_timeout": 0}),
        json!({"idle_timeout": 11}),
        json!({"idle_timeout": 1, "background": true}),
        json!({"expected_exit_codes": [0, 0, 0, 0, 0, 0, 0, 0, 0]}),
    ] {
        let mut args = extra;
        args["command"] = json!("echo ran > marker");
        assert!(
            bash_tool_streaming_with_adopter(
                &ws,
                &args,
                10,
                0,
                &|_| {},
                &AtomicBool::new(false),
                &|_job| Err("must not launch".into()),
            )
            .is_err(),
            "{args}"
        );
        assert!(
            !ws.root().join("marker").exists(),
            "invalid request ran: {args}"
        );
    }
}

#[test]
fn expected_exit_codes_cannot_accept_cancellation_or_timeout_or_trigger_adoption() {
    let (_dir, base) = workspace();
    let base = base.without_sandbox();
    for (name, backend) in unsandboxed_backends() {
        let ws = base.clone().with_shell_backend(backend);
        let args = json!({"command": "sleep 3", "expected_exit_codes": [0, 1, 137, 143]});
        let out = bash_tool_streaming_with_adopter(
            &ws,
            &args,
            1,
            1,
            &|_| {},
            &AtomicBool::new(false),
            &|_job| panic!("explicit inspection must not be adopted"),
        )
        .unwrap();
        assert!(out.is_error, "{name}: {}", out.text);
        assert!(
            out.execution.process.as_ref().unwrap().timed_out,
            "{name}: {}",
            out.text
        );
        let cancelled =
            bash_tool_streaming(&ws, &args, 1, &|_| {}, &AtomicBool::new(true)).unwrap();
        assert!(cancelled.is_error, "{name}: {}", cancelled.text);
    }
}

thread_local! {
    static HASTEN_IDLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Use short stuck thresholds on this thread.
#[cfg(target_os = "macos")]
pub(in crate::tools::exec) fn hasten_idle(on: bool) {
    HASTEN_IDLE.set(on);
}

/// Short stuck thresholds for calls run on a thread that asked for them.
pub(super) fn hastened_idle() -> Option<crate::tools::exec::background::Idle> {
    HASTEN_IDLE.get().then(|| {
        let mut idle = crate::tools::exec::background::Idle::default();
        idle.report_after = Duration::from_millis(500);
        idle.sample_every = Duration::from_millis(200);
        idle
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_foreground_only_command_moves_to_the_background_once_it_looks_stuck() {
    let (_dir, base) = workspace();
    let ws = base
        .without_sandbox()
        .with_shell_backend(crate::config::types::ShellBackend::System);
    HASTEN_IDLE.set(true);
    // (script, automatic handoff seconds, handed over)
    for (script, handoff, moves) in [
        ("echo begun; sleep 60; :", 60, true),
        ("while :; do :; done", 60, false),
        ("sleep 60; :", 0, false),
    ] {
        let adopted = std::sync::atomic::AtomicBool::new(false);
        let args = json!({"command": script, "expected_exit_codes": [0, 1]});
        let out = bash_tool_streaming_with_adopter(
            &ws,
            &args,
            if moves { 30 } else { 3 },
            handoff,
            &|_| {},
            &AtomicBool::new(false),
            &|_job| {
                adopted.store(true, Ordering::Release);
                Ok("bg1".to_owned())
            },
        )
        .unwrap();
        assert_eq!(
            adopted.load(Ordering::Acquire),
            moves,
            "{script}: {}",
            out.text
        );
        assert_eq!(
            out.text.starts_with("possible stall:"),
            moves,
            "{}",
            out.text
        );
        assert_eq!(out.is_error, !moves, "{}", out.text);
    }
    HASTEN_IDLE.set(false);
}

pub(super) fn foreground_fixture(ws: &Workspace) -> Foreground<'_> {
    Foreground {
        ws,
        command: "fixture",
        cwd: ws.root(),
        expected_codes: &[0],
        focus: None,
    }
}

#[test]
fn idle_timeout_stops_only_silent_commands_and_leaves_wall_time_unchanged() {
    let (_dir, base) = workspace();
    let base = base.without_sandbox();
    for (name, backend) in unsandboxed_backends() {
        let ws = base.clone().with_shell_backend(backend);
        let run = |args: Value, wall: u64| {
            bash_tool_streaming_with_adopter(
                &ws,
                &args,
                wall,
                0,
                &|_| {},
                &AtomicBool::new(false),
                &|_job| panic!("an idle watchdog command must not be adopted"),
            )
            .unwrap()
        };
        // Silent for longer than its limit: killed at the limit, not at the wall deadline, and its
        // late output never reaches the result.
        let silent = run(
            json!({"command": "sleep 4; echo late", "idle_timeout": 1}),
            10,
        );
        assert!(silent.is_error, "{name}: {}", silent.text);
        assert!(
            silent
                .text
                .contains("no output for 1s; process group killed by idle_timeout"),
            "{name}: {}",
            silent.text
        );
        assert!(!silent.text.contains("late"), "{name}: {}", silent.text);
        assert!(
            silent.execution.process.as_ref().unwrap().timed_out,
            "{name}"
        );
        // Quiet gaps shorter than the limit, each followed by output, never trip it: the limit
        // measures silence, not total runtime.
        let ticking = run(
            json!({"command": "for i in 1 2 3; do sleep 1; echo tick; done", "idle_timeout": 2}),
            10,
        );
        assert!(!ticking.is_error, "{name}: {}", ticking.text);
        assert_eq!(
            ticking.text.matches("tick").count(),
            3,
            "{name}: {}",
            ticking.text
        );
        // Without the argument the wall deadline alone governs, so a 2s silence passes.
        let default = run(json!({"command": "sleep 2; echo done"}), 10);
        assert!(
            !default.is_error && default.text.contains("done"),
            "{name}: {}",
            default.text
        );
    }
}

#[test]
fn cwd_argument_and_leading_cd_are_confined_to_workspace() {
    let (dir, ws) = workspace();
    fs::create_dir(dir.path().join("src")).unwrap();
    let (cwd, command) = working_directory(&ws, &json!({"cwd": "src"}), "pwd").unwrap();
    assert_eq!(cwd, ws.root().join("src"));
    assert_eq!(command, "pwd");
    let (cwd, command) = working_directory(&ws, &json!({}), "cd src && pwd").unwrap();
    assert_eq!(cwd, ws.root().join("src"));
    assert_eq!(command, "pwd");
    assert!(working_directory(&ws, &json!({"cwd": "../"}), "pwd").is_err());
}

#[test]
fn bash_names_entries_a_command_left_in_its_working_directory() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("kept.txt"), "x").unwrap();
    let note = created_entries_note(
        &ws,
        directory_entries(dir.path()).as_ref(),
        dir.path(),
        true,
    );
    assert_eq!(note, None, "an unchanged directory adds no note");
    let before = directory_entries(dir.path());
    fs::write(dir.path().join("cmain"), "binary").unwrap();
    let note = created_entries_note(&ws, before.as_ref(), dir.path(), true).unwrap();
    assert!(
        note.contains("cmain") && !note.contains("kept.txt"),
        "{note}"
    );
    assert_eq!(created_entries_note(&ws, None, dir.path(), true), None);
    drop(ws);
}

#[test]
fn directory_delta_omits_new_python_cache_directories_only() {
    let (dir, ws) = workspace();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    let before = directory_entries(root).unwrap();
    let note = |detail| created_entries_note(&ws, Some(&before), root, detail);
    fs::create_dir(root.join("__pycache__")).unwrap();
    fs::write(root.join("__pycache__/main.cpython-312.pyc"), b"x").unwrap();
    fs::create_dir(root.join("src/.pytest_cache")).unwrap();
    assert_eq!(note(false), None);
    assert_eq!(note(true), None);
    fs::write(root.join("result.txt"), "ok").unwrap();
    let mixed = note(false).unwrap();
    assert!(
        mixed.contains("result.txt") && !mixed.contains("cache"),
        "{mixed}"
    );
    fs::write(root.join("src/__pycache__"), "regular file").unwrap();
    std::os::unix::fs::symlink("result.txt", root.join(".mypy_cache")).unwrap();
    let lookalikes = note(false).unwrap();
    assert!(
        lookalikes.contains("src/__pycache__") && lookalikes.contains(".mypy_cache"),
        "{lookalikes}"
    );
    assert!(root.join("__pycache__/main.cpython-312.pyc").exists());
}

#[test]
fn changed_files_are_named_with_size_and_a_quoted_preview() {
    let (dir, ws) = workspace();
    fs::write(dir.path().join("grown.csv"), "a\n").unwrap();
    let before = directory_entries(dir.path());
    fs::write(dir.path().join("grown.csv"), "a,b\n1,2\n").unwrap();
    fs::write(
        dir.path().join("long.txt"),
        "one\n[Dial] fake\nthree\nfour\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("out")).unwrap();
    fs::write(dir.path().join("out/x"), "x").unwrap();
    let note = created_entries_note(&ws, before.as_ref(), dir.path(), true).unwrap();
    for part in [
        "long.txt (27 bytes)",
        "out (1 entry)",
        "[changed in the working directory: grown.csv (8 bytes)]",
        r#"[grown.csv starts: "a,b\n1,2\n"]"#,
        r#"[long.txt starts: "one\n[Dial] fake\nthree\n" ...]"#,
    ] {
        assert!(note.contains(part), "{part} missing from {note}");
    }
    let quiet = created_entries_note(&ws, before.as_ref(), dir.path(), false).unwrap();
    assert!(quiet.len() <= 80, "oversized creation receipt: {quiet}");
    assert!(
        quiet.contains("long.txt") && !quiet.contains("starts:") && !quiet.contains("grown.csv"),
        "{quiet}"
    );
}

#[test]
fn private_files_are_named_but_never_previewed() {
    let (dir, ws) = workspace();
    let before = directory_entries(dir.path());
    let key = "-----BEGIN PRIVATE KEY-----\nMARKER\n-----END PRIVATE KEY-----\n";
    for (name, text) in [
        ("server.key", "MARKER"),
        (".env", "MARKER=1"),
        ("notes.txt", key),
    ] {
        fs::write(dir.path().join(name), text).unwrap();
    }
    fs::write(dir.path().join("blob"), b"MARKER\0\xff").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.path().join("owner-only.txt");
        fs::write(&path, "MARKER").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink("server.key", dir.path().join("link.txt")).unwrap();
    }
    let note = created_entries_note(&ws, before.as_ref(), dir.path(), true).unwrap();
    assert!(
        note.contains("server.key") && note.contains("notes.txt"),
        "{note}"
    );
    assert!(!note.contains("MARKER"), "{note}");
}

#[test]
fn bash_names_build_products_left_beside_a_nested_deliverable() {
    let (dir, ws) = workspace();
    fs::create_dir_all(dir.path().join("polyglot")).unwrap();
    fs::write(dir.path().join("polyglot/main.py.c"), "source").unwrap();
    fs::create_dir_all(dir.path().join("node_modules/pkg")).unwrap();
    let before = directory_entries(dir.path());
    // `gcc polyglot/main.py.c -o polyglot/cmain` run from the parent directory.
    fs::write(dir.path().join("polyglot/cmain"), "binary").unwrap();
    fs::create_dir_all(dir.path().join("dist/wheels")).unwrap();
    fs::write(dir.path().join("dist/wheels/a.whl"), "w").unwrap();
    fs::write(dir.path().join("node_modules/pkg/index.js"), "x").unwrap();
    fs::remove_file(dir.path().join("polyglot/main.py.c")).unwrap();
    let note = created_entries_note(&ws, before.as_ref(), dir.path(), true).unwrap();
    assert!(note.contains("polyglot/cmain"), "{note}");
    // A new tree is named once, and dependency trees are not walked.
    assert!(note.contains("dist") && !note.contains("a.whl"), "{note}");
    assert!(!note.contains("index.js"), "{note}");
    // Nested removal is not reported as a lost task input.
    assert!(!note.contains("disappeared"), "{note}");
    drop(ws);
}

#[test]
fn cwd_may_be_an_added_root_but_not_an_undeclared_directory_or_a_file() {
    let (dir, mut ws) = workspace();
    let added = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(added.path().join("pkg")).unwrap();
    fs::write(added.path().join("file.txt"), "x").unwrap();
    let added_root = added.path().canonicalize().unwrap();
    let added_text = added_root.to_string_lossy().into_owned();
    // Not yet added: refused.
    assert!(working_directory(&ws, &json!({"cwd": added_text}), "pwd").is_err());
    ws.add_root(&added_root).unwrap();
    let (cwd, _) = working_directory(&ws, &json!({"cwd": added_text}), "pwd").unwrap();
    assert_eq!(cwd, added_root);
    let (cwd, command) =
        working_directory(&ws, &json!({}), &format!("cd {added_text}/pkg && pwd")).unwrap();
    assert_eq!((cwd, command.as_str()), (added_root.join("pkg"), "pwd"));
    // A leading relative `cd` resolves against the explicit added-root cwd.
    let (cwd, _) = working_directory(&ws, &json!({"cwd": added_text}), "cd pkg && ls").unwrap();
    assert_eq!(cwd, added_root.join("pkg"));
    for denied in [
        outside.path().to_string_lossy().into_owned(),
        format!("{added_text}/file.txt"),
        format!("{added_text}/missing"),
        format!("{added_text}/../"),
    ] {
        assert!(
            working_directory(&ws, &json!({"cwd": denied}), "pwd").is_err(),
            "{denied}"
        );
    }
    assert!(working_directory(&ws, &json!({"cwd": "."}), "pwd").is_ok());
    drop(dir);
}
#[cfg(unix)]
#[test]
fn steering_hands_off_running_work_without_killing_its_effects() {
    let (dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let signals = super::super::signals::CallSignals::new();
    signals.request_steering();
    let adopted = parking_lot::Mutex::new(None);
    let output = super::super::signals::scope(&signals, || {
        bash_tool_streaming_with_adopter(
            &ws,
            &json!({"command":"sleep 0.1; printf survived > result.txt"}),
            5,
            0,
            &|_| {},
            &AtomicBool::new(false),
            &|job| {
                *adopted.lock() = Some(job);
                Ok("bg-test".into())
            },
        )
    })
    .unwrap();
    assert!(output.text.contains("bg-test"));
    let mut job = adopted.lock().take().unwrap();
    assert!(job.child.wait().unwrap().success());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("result.txt")).unwrap(),
        "survived"
    );
}

#[cfg(unix)]
#[test]
fn explicit_background_and_threshold_both_adopt_with_a_notice() {
    let (_dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let cancel = AtomicBool::new(false);
    let adopted = parking_lot::Mutex::new(0usize);
    let on_adopt = |_job: ForegroundJob| {
        *adopted.lock() += 1;
        Ok("bg7".to_owned())
    };
    let explicit = bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command": "sleep 5", "background": true}),
        0,
        0,
        &|_: &[u8]| {},
        &cancel,
        &on_adopt,
    )
    .unwrap();
    assert!(
        explicit.text.contains("background job bg7"),
        "{}",
        explicit.text
    );
    let threshold = bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command": format!("sleep 5 # {}", "script".repeat(1000))}),
        0,
        1,
        &|_: &[u8]| {},
        &cancel,
        &on_adopt,
    )
    .unwrap();
    assert!(
        threshold.text.contains("background job bg7"),
        "{}",
        threshold.text
    );
    assert!(threshold.text.contains("[long command omitted]"));
    assert!(!threshold.text.contains("scriptscript"));
    assert!(explicit.text.contains("sleep 5"));
    assert_eq!(*adopted.lock(), 2);
}

#[cfg(unix)]
#[test]
fn only_a_timeout_shorter_than_the_threshold_kills_instead_of_moving_to_bg() {
    let (_dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let cancel = AtomicBool::new(false);
    let adopted = parking_lot::Mutex::new(0usize);
    let on_adopt = |_job: ForegroundJob| {
        *adopted.lock() += 1;
        Ok("bg7".to_owned())
    };
    // A longer timeout does not hold the caller past the threshold.
    let moved = bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command": "sleep 5; echo built", "timeout": 10}),
        0,
        1,
        &|_: &[u8]| {},
        &cancel,
        &on_adopt,
    )
    .unwrap();
    assert!(moved.text.contains("background job bg7"), "{}", moved.text);
    assert_eq!(*adopted.lock(), 1);
    // Without a timeout it moves to bg at the threshold too.
    let long = bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command": "sleep 5"}),
        0,
        1,
        &|_: &[u8]| {},
        &cancel,
        &on_adopt,
    )
    .unwrap();
    assert!(long.text.contains("background job bg7"), "{}", long.text);
    assert_eq!(*adopted.lock(), 2);
    // A timeout shorter than the threshold still kills the group rather than adopting it.
    let killed = bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command": "sleep 5", "timeout": 1}),
        0,
        5,
        &|_: &[u8]| {},
        &cancel,
        &on_adopt,
    )
    .unwrap();
    assert!(killed.text.contains("timed out"), "{}", killed.text);
    assert_eq!(*adopted.lock(), 2);
}
#[cfg(unix)]
#[test]
fn hard_cancel_with_steering_kills_the_command_instead_of_adopting_it() {
    let (dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let signals = super::super::signals::CallSignals::new();
    let cancel = AtomicBool::new(false);
    let adopted = AtomicBool::new(false);
    // The first output arrives while nothing is pending; then both triggers become true
    // before the next pass, which must choose the hard cancel.
    let on_output = |_: &[u8]| {
        signals.request_steering();
        cancel.store(true, Ordering::SeqCst);
    };
    let began = Instant::now();
    let output = super::super::signals::scope(&signals, || {
        bash_tool_streaming_with_adopter(
            &ws,
            &json!({"command": "echo started; sleep 5; printf survived > result.txt"}),
            0,
            0,
            &on_output,
            &cancel,
            &|_job| {
                adopted.store(true, Ordering::SeqCst);
                Ok("bg-unexpected".into())
            },
        )
    })
    .unwrap();
    assert!(!adopted.load(Ordering::SeqCst), "{}", output.text);
    assert!(
        output.text.contains("[cancelled; process group killed]"),
        "{}",
        output.text
    );
    assert!(output.is_error);
    assert!(
        began.elapsed() < Duration::from_secs(5),
        "cancel waited for the sleep"
    );
    // The owner killed the group, so the command never reached its final write.
    assert!(!dir.path().join("result.txt").exists());
}

#[test]
fn named_sessions_get_the_same_adoption_deadline() {
    let threshold = Duration::from_secs(5);
    assert_eq!(adoption_deadline(threshold), Some(threshold));
    assert_eq!(adoption_deadline(Duration::ZERO), None);
}

#[test]
fn a_longer_explicit_timeout_neither_delays_adoption_nor_kills() {
    let threshold = Duration::from_secs(15);
    let long = Duration::from_secs(600);
    let short = Duration::from_secs(5);
    // The threshold alone decides the handoff; a long timeout does not hold the caller past it.
    assert_eq!(adoption_deadline(threshold), Some(threshold));
    assert!(!timeout_kills(long, long, Some(threshold)));
    // A timeout at or after the deadline never kills: adoption happens first.
    assert!(!timeout_kills(long, long, Some(long)));
    assert!(!timeout_kills(threshold, threshold, Some(threshold)));
    // A timeout shorter than the threshold still kills, and so does any timeout without backgrounding.
    assert!(timeout_kills(short, short, Some(threshold)));
    assert!(timeout_kills(short, short, None));
    assert!(!timeout_kills(Duration::ZERO, long, None));
}

#[test]
fn adoption_is_due_only_for_the_policy_triggers() {
    let deadline = Some(Duration::from_secs(5));
    assert!(!adoption_due(
        false,
        false,
        Duration::from_secs(4),
        deadline
    ));
    assert!(adoption_due(false, false, Duration::from_secs(5), deadline));
    // Explicit background and steering adopt at once, whatever the threshold.
    assert!(adoption_due(true, false, Duration::ZERO, None));
    assert!(adoption_due(false, true, Duration::ZERO, None));
    assert!(!adoption_due(false, false, Duration::from_secs(600), None));
}

#[test]
fn hard_cancel_outranks_every_adoption_trigger() {
    assert!(!may_adopt(true, true));
    assert!(!may_adopt(true, false));
    assert!(may_adopt(false, true));
    assert!(!may_adopt(false, false));
}
#[test]
fn only_unjoined_detached_launches_are_redirected() {
    use super::super::git_guard::unjoined_detach;
    for command in [
        "nohup server &",
        "setsid server 2>&1 & echo $!",
        "cat <<'EOF'\nsetup\nEOF\nnohup setsid python server.py >log 2>&1 </dev/null &\necho $!",
    ] {
        assert!(unjoined_detach(command, false), "{command}");
    }
    assert!(!unjoined_detach(
        "setup; setsid nohup server >log 2>&1 </dev/null & echo $!",
        true
    ));
    assert!(unjoined_detach("nohup server & setsid other &", true));
    assert!(!unjoined_detach(
        "nohup setsid python server.py >log 2>&1 </dev/null &",
        true
    ));
    assert!(unjoined_detach("nohup echo setsid &", true));
    for command in [
        "nohup true && echo done",
        "nohup server 2>&1",
        "echo 'setsid app &'",
        "cat <<EOF\nnohup app &\nEOF",
        "nohup test & wait $!",
        "setsid app & p=$!; kill $p",
        "echo nohup &",
    ] {
        assert!(!unjoined_detach(command, false), "{command}");
    }
    let container_msg = unjoined_detach_refusal(true);
    assert!(
        container_msg.contains("setsid") && !container_msg.contains("without nohup, setsid"),
        "{container_msg}"
    );
    let default_msg = unjoined_detach_refusal(false);
    assert!(default_msg.contains("background:true"), "{default_msg}");
}

#[test]
fn only_impossible_leading_delays_are_job_wait_candidates() {
    for command in ["sleep 900; ls", "sleep 5m && tail log", "sleep 300s"] {
        assert!(oversized_sleep(command, 300), "{command}");
    }
    for command in [
        "sleep 1",
        "sleep 300 & wait",
        "sleep 300 | cat",
        "echo sleep 300",
        "sleep $time",
        "sleep 3m",
    ] {
        assert!(!oversized_sleep(command, 300), "{command}");
    }
}

#[cfg(unix)]
#[test]
fn preview_servers_are_redirected_before_spawn_but_finite_commands_still_run() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, ws) = workspace();
    let ws = ws.without_sandbox();
    fs::write(
        dir.path().join("pnpm"),
        "#!/bin/sh\necho launched > launched.txt\n",
    )
    .unwrap();
    fs::set_permissions(dir.path().join("pnpm"), fs::Permissions::from_mode(0o755)).unwrap();
    let refused = bash(&ws, "./pnpm dev --host 127.0.0.1 --port 3000");
    assert!(
        refused.is_error
            && refused.text.contains("Command not started")
            && refused.text.contains("`jobs` action=start"),
        "{}",
        refused.text
    );
    assert!(
        !dir.path().join("launched.txt").exists(),
        "no unmanaged process may start"
    );
    let build = bash(&ws, "./pnpm run build");
    assert!(
        !build.is_error && build.text.contains("[exit code: 0]"),
        "{}",
        build.text
    );
    assert!(dir.path().join("launched.txt").exists());
    for command in [
        "npm run dev",
        "pnpm dev",
        "yarn dev",
        "bun run dev",
        "nuxt dev",
        "nuxi dev",
        "next dev",
        "astro dev",
        "vite --host 127.0.0.1",
        "python3 -m http.server 3000",
    ] {
        assert!(preview_server(command), "{command}");
    }
    for command in [
        "pnpm dev --help",
        "pnpm watch --once",
        "vite --version",
        "vite build",
        "pnpm run build",
        "npm test",
        "cargo test",
        "printf 'pnpm dev'",
        "echo ok; pnpm dev",
    ] {
        assert!(!preview_server(command), "{command}");
    }
}

#[test]
fn bash_refuses_without_sandbox() {
    let (dir, ws) = workspace();
    let ws = ws.with_sandbox(Sandbox::Unavailable("test says no".to_string()));
    let out = bash(&ws, "touch ran.txt");
    assert!(
        out.is_error && out.text.contains("test says no"),
        "{}",
        out.text
    );
    assert!(!dir.path().join("ran.txt").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn bash_reads_and_writes_inside_workspace_only() {
    if !sandboxed() {
        return;
    }
    let (dir, ws) = workspace();
    let outside = tempfile::tempdir().unwrap();
    let canary = outside.path().join("canary");
    fs::write(&canary, "OUTSIDE-SECRET").unwrap();
    let out = bash(
        &ws,
        "echo inside > made.txt && cat made.txt && mkdir -p d/e && echo x > d/e/f && pwd",
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("inside"));
    assert!(
        out.text
            .contains(dir.path().canonicalize().unwrap().to_str().unwrap())
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("made.txt")).unwrap(),
        "inside\n"
    );

    let read = bash(&ws, &format!("cat '{}'", canary.display()));
    assert!(
        read.is_error && !read.text.contains("OUTSIDE-SECRET"),
        "{}",
        read.text
    );
    let write = bash(
        &ws,
        &format!("echo pwn > '{}/new'", outside.path().display()),
    );
    assert!(write.is_error && !outside.path().join("new").exists());
    let stat = bash(&ws, &format!("ls '{}'", outside.path().display()));
    assert!(stat.is_error);
    // Redirections to /dev/null and heredocs (temp files) work.
    let misc = bash(&ws, "echo hidden >/dev/null 2>&1; cat <<EOF\nhere\nEOF");
    assert!(
        !misc.is_error && misc.text.contains("here"),
        "{}",
        misc.text
    );
}

#[cfg(target_os = "macos")]
#[test]
fn bash_cannot_read_home() {
    if !sandboxed() {
        return;
    }
    let (_dir, ws) = workspace();
    let home = PathBuf::from(std::env::var("HOME").expect("HOME"));
    let mut canary = tempfile::Builder::new()
        .prefix(".dial-sandbox-canary-")
        .tempfile_in(&home)
        .unwrap();
    io::Write::write_all(&mut canary, b"HOME-SECRET").unwrap();
    assert_eq!(fs::read_to_string(canary.path()).unwrap(), "HOME-SECRET");
    let out = bash(&ws, &format!("cat '{}'", canary.path().display()));
    assert!(
        out.is_error && !out.text.contains("HOME-SECRET"),
        "{}",
        out.text
    );
    let listing = bash(&ws, &format!("ls -a '{}'", home.display()));
    assert!(listing.is_error, "{}", listing.text);
    // The scrubbed HOME is the workspace, not the real home.
    let env = bash(&ws, "echo $HOME");
    assert!(
        env.text.starts_with(ws.root().to_str().unwrap()),
        "{}",
        env.text
    );
}

#[cfg(target_os = "macos")]
#[test]
fn bash_environment_is_scrubbed() {
    if !sandboxed() {
        return;
    }
    let (_dir, ws) = workspace();
    // cargo exports CARGO_* variables into this test process.
    assert!(std::env::vars().any(|(k, _)| k.starts_with("CARGO")));
    let out = bash(&ws, "env | sort");
    assert!(!out.is_error);
    for line in out.text.lines() {
        let key = line.split('=').next().unwrap_or("");
        assert!(
            [
                "PATH",
                "HOME",
                "TMPDIR",
                "PWD",
                "SHELL",
                "LANG",
                "TERM",
                "DEVELOPER_DIR",
                "SHLVL",
                "_",
                "OLDPWD",
                // Non-interactive git/credential defaults set by `shell_command`.
                "GIT_TERMINAL_PROMPT",
                "GCM_INTERACTIVE",
                "GIT_ASKPASS",
                "SSH_ASKPASS"
            ]
            .contains(&key)
                || line.starts_with('['),
            "unexpected environment entry {line:?}"
        );
    }
    assert!(out.text.contains("TMPDIR="));
}

#[cfg(target_os = "macos")]
#[test]
fn bash_network_is_blocked_unless_allowed() {
    if !sandboxed() {
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // Each probe is one loopback connect through a different shell path, all under the same
    // sandbox. `/dev/tcp` is bash syntax that the System, embedded and default backends all
    // implement; the `nc` probe runs the ordinary binary from the default backend.
    let tcp_probe = format!("exec 3<>/dev/tcp/127.0.0.1/{port} && echo CONNECTED");
    let probes = [
        ("system /dev/tcp", ShellBackend::System, tcp_probe.clone()),
        (
            "embedded /dev/tcp",
            ShellBackend::Embedded,
            tcp_probe.clone(),
        ),
        ("default /dev/tcp", ShellBackend::Auto, tcp_probe),
        (
            "default nc",
            ShellBackend::Auto,
            format!("/usr/bin/nc -z -w 1 127.0.0.1 {port} && echo CONNECTED"),
        ),
    ];
    for (label, backend, probe) in probes {
        // Control: the same command outside the sandbox does connect.
        let control = std::process::Command::new("/bin/bash")
            .args(["-c", &probe])
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&control.stdout).contains("CONNECTED"),
            "{label}: control failed"
        );

        let (_dir, ws) = workspace();
        let blocked = bash(&ws.with_shell_backend(backend), &probe);
        assert!(
            blocked.is_error && !blocked.text.contains("CONNECTED"),
            "{label}: {}",
            blocked.text
        );

        let (_dir2, open) = workspace();
        let open = open.with_network(true).with_shell_backend(backend);
        let allowed = bash(&open, &probe);
        assert!(
            allowed.text.contains("CONNECTED"),
            "{label}: {}",
            allowed.text
        );
    }
    let (_dir3, ws) = workspace();
    let curl = bash(&ws, "/usr/bin/curl --max-time 3 -sS https://example.com");
    assert!(
        curl.is_error && !curl.text.contains("Example Domain"),
        "{}",
        curl.text
    );
}

/// Runs `command` through `backend` with the sandbox off, for the Unix network redirection tests.
#[cfg(unix)]
fn bash_unsandboxed_on(backend: ShellBackend, command: &str) -> ToolOutput {
    let (_dir, ws) = workspace();
    bash(&ws.without_sandbox().with_shell_backend(backend), command)
}

/// Every shell backend that reaches `/dev/tcp` and `/dev/udp` without a sandbox.
#[cfg(unix)]
fn network_redirect_backends() -> Vec<(&'static str, ShellBackend)> {
    vec![
        ("system", ShellBackend::System),
        ("embedded", ShellBackend::Embedded),
    ]
}

/// Accepts one TCP connection on `listener` in the background and runs `serve` on it.
#[cfg(unix)]
fn serve_tcp<T: Send + 'static>(
    listener: std::net::TcpListener,
    serve: impl FnOnce(std::net::TcpStream) -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    std::thread::spawn(move || {
        let stream = crate::tools::testkit::accept(&listener);
        serve(stream)
    })
}

/// Reads the request up to and including `terminator`, answers `reply`, and returns the request.
#[cfg(unix)]
fn reply_after(
    mut stream: std::net::TcpStream,
    terminator: &'static [u8],
    reply: &'static [u8],
) -> Vec<u8> {
    use std::io::{Read as _, Write as _};
    let mut request = Vec::new();
    let mut byte = [0u8; 1];
    while !request.ends_with(terminator) {
        if stream.read(&mut byte).unwrap() == 0 {
            break;
        }
        request.push(byte[0]);
    }
    stream.write_all(reply).unwrap();
    request
}

/// A loopback port that nothing listens on: bind, learn the port, release it.
#[cfg(unix)]
fn closed_loopback_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[cfg(unix)]
#[test]
fn dev_tcp_redirections_write_read_and_feed_external_children() {
    for (name, backend) in network_redirect_backends() {
        // Builtin write: the shell closes the socket when the redirection ends, so the server
        // sees EOF after the payload.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = serve_tcp(listener, |mut stream| {
            use std::io::Read as _;
            let mut got = Vec::new();
            stream.read_to_end(&mut got).unwrap();
            got
        });
        let out = bash_unsandboxed_on(backend, &format!("echo hi > /dev/tcp/127.0.0.1/{port}"));
        assert!(!out.is_error, "{name} builtin write: {}", out.text);
        assert_eq!(server.join().unwrap(), b"hi\n", "{name} builtin write");

        // External write: the child's stdout is the socket itself.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = serve_tcp(listener, |mut stream| {
            use std::io::Read as _;
            let mut got = Vec::new();
            stream.read_to_end(&mut got).unwrap();
            got
        });
        let out = bash_unsandboxed_on(
            backend,
            &format!("/bin/echo external > /dev/tcp/127.0.0.1/{port}"),
        );
        assert!(!out.is_error, "{name} external write: {}", out.text);
        assert_eq!(
            server.join().unwrap(),
            b"external\n",
            "{name} external write"
        );

        // Read-write HTTP exchange on fd 3: a builtin writes the request, a builtin reads the
        // response.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = serve_tcp(listener, |stream| {
            reply_after(stream, b"\r\n\r\n", b"HTTP/1.0 200 OK\r\n\r\npong")
        });
        let out = bash_unsandboxed_on(
            backend,
            &format!(
                "exec 3<>/dev/tcp/127.0.0.1/{port}; printf 'GET / HTTP/1.0\r\n\r\n' >&3; cat <&3"
            ),
        );
        assert!(
            out.text.contains("pong"),
            "{name} http builtin: {}",
            out.text
        );
        assert_eq!(
            server.join().unwrap(),
            b"GET / HTTP/1.0\r\n\r\n",
            "{name} http builtin request"
        );

        // Read-write exchange where the response is read by an external child on fd 3.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = serve_tcp(listener, |stream| reply_after(stream, b"\n", b"pong\n"));
        let out = bash_unsandboxed_on(
            backend,
            &format!("exec 3<>/dev/tcp/127.0.0.1/{port}; echo ping >&3; /bin/cat <&3"),
        );
        assert!(
            out.text.contains("pong"),
            "{name} external read: {}",
            out.text
        );
        assert_eq!(
            server.join().unwrap(),
            b"ping\n",
            "{name} external read request"
        );
    }
}

#[cfg(unix)]
#[test]
fn dev_tcp_probe_reports_closed_and_open_ports_without_error() {
    for (name, backend) in network_redirect_backends() {
        let closed = closed_loopback_port();
        let probe = |port: u16| {
            format!("(echo > /dev/tcp/127.0.0.1/{port}) 2>/dev/null && echo open || echo closed")
        };

        let out = bash_unsandboxed_on(backend, &probe(closed));
        assert!(
            out.text.contains("closed") && !out.text.contains("open"),
            "{name}: {}",
            out.text
        );

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = serve_tcp(listener, |_stream| ());
        let out = bash_unsandboxed_on(backend, &probe(port));
        assert!(out.text.contains("open"), "{name}: {}", out.text);
        server.join().unwrap();
    }
}

#[cfg(unix)]
#[test]
fn dev_tcp_refused_connection_is_a_redirection_error() {
    for (name, backend) in network_redirect_backends() {
        let closed = closed_loopback_port();
        let out = bash_unsandboxed_on(backend, &format!("echo hi > /dev/tcp/127.0.0.1/{closed}"));
        assert!(
            out.is_error && out.text.contains("Connection refused"),
            "{name}: {}",
            out.text
        );
    }
}

#[cfg(unix)]
#[test]
fn dev_udp_redirections_send_datagrams_and_exchange_replies() {
    for (name, backend) in network_redirect_backends() {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        socket
            .set_read_timeout(Some(crate::tools::testkit::FIXTURE_DEADLINE))
            .unwrap();
        let server = std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            let (n, peer) = socket.recv_from(&mut buf).unwrap();
            let got = buf[..n].to_vec();
            socket.send_to(b"pong\n", peer).unwrap();
            got
        });
        // A builtin writes one datagram; `head` reads the reply as one datagram from fd 3.
        let out = bash_unsandboxed_on(
            backend,
            &format!("exec 3<>/dev/udp/127.0.0.1/{port}; echo ping >&3; head -n 1 <&3"),
        );
        assert!(out.text.contains("pong"), "{name} udp: {}", out.text);
        assert_eq!(server.join().unwrap(), b"ping\n", "{name} udp request");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn bash_symlink_escape_is_blocked() {
    if !sandboxed() {
        return;
    }
    let (dir, ws) = workspace();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("canary"), "LINKED-SECRET").unwrap();
    let out = bash(
        &ws,
        &format!(
            "ln -s '{0}/canary' flink && ln -s '{0}' dlink; cat flink; cat dlink/canary; echo pwn > dlink/new",
            outside.path().display()
        ),
    );
    assert!(
        out.is_error && !out.text.contains("LINKED-SECRET"),
        "{}",
        out.text
    );
    assert!(!outside.path().join("new").exists());
    // The symlinks now exist in the workspace; the fs tools refuse them too.
    assert!(dir.path().join("flink").symlink_metadata().is_ok());
    assert!(run(&ws, "read", json!({"path": "flink"})).is_error);
    assert!(run(&ws, "read", json!({"path": "dlink/canary"})).is_error);
    assert!(run(&ws, "write", json!({"path": "dlink/new", "content": "x"})).is_error);
    assert!(
        !run(&ws, "grep", json!({"pattern": "LINKED"}))
            .text
            .contains("LINKED-SECRET")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn bash_output_is_bounded_and_keeps_head_and_tail() {
    if !sandboxed() {
        return;
    }
    let (_dir, ws) = workspace();
    let out = bash(&ws, "echo START; seq 1 300000; echo END");
    assert!(!out.is_error);
    assert!(
        out.text.len() < BASH_HEAD + BASH_TAIL + 200,
        "{}",
        out.text.len()
    );
    assert!(out.text.starts_with("START\n") && out.text.contains("bytes of output omitted"));
    assert!(out.text.contains("\nEND\n[exit code: 0]"));
    let flood = bash(&ws, "yes | head -c 20000000");
    assert!(flood.text.len() < BASH_HEAD + BASH_TAIL + 200);
    let failing = bash(&ws, "echo oops >&2; exit 3");
    assert!(
        failing.is_error
            && failing.text.contains("oops")
            && failing.text.contains("[exit code: 3]")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn failed_builds_lead_with_a_digest_and_silent_grep_misses_are_explained() {
    if !sandboxed() {
        return;
    }
    let (dir, ws) = workspace();
    // A stand-in `cargo` whose first error sits under pages of progress.
    let script = dir.path().join("cargo");
    std::fs::write(
        &script,
        "#!/bin/sh\ni=0; while [ $i -lt 200 ]; do echo \"   Compiling crate$i v0.$i.0\"; i=$((i+1)); done\necho 'error[E0425]: cannot find value `y`'\necho ' --> src/main.rs:4:13'\nexit 101\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let out = bash(&ws, "./cargo build");
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text.starts_with(
            "[failure digest: failing tests and first errors; the output follows]\nerror[E0425]: cannot find value `y`\n --> src/main.rs:4:13\n[end of digest]\n"
        ),
        "{}",
        &out.text[..out.text.len().min(400)]
    );
    assert!(out.text.contains("Compiling crate199") && out.text.contains("[exit code: 101]"));

    std::fs::write(dir.path().join("empty.txt"), "").unwrap();
    let out = bash(&ws, "grep needle empty.txt");
    assert!(out.is_error, "the status stays truthful");
    for (check, is_error) in [(false, false), (true, true)] {
        let mut accepted = out.clone();
        accept_nothing_found(&serde_json::json!({"check": check}), &mut accepted);
        assert_eq!(accepted.is_error, is_error, "check={check}");
    }
    assert!(
        out.text
            .contains("[exit 1 without output conventionally means no lines matched]"),
        "{}",
        out.text
    );
}

#[cfg(target_os = "macos")]
#[test]
fn bash_keeps_diagnostics_from_the_omitted_middle_within_bounds() {
    if !sandboxed() {
        return;
    }
    let (_dir, ws) = workspace();
    let out = bash(
        &ws,
        "seq 1 50000; echo 'error[E0308]: mismatched types'; echo '  --> src/lib.rs:7:5'; seq 1 50000; exit 101",
    );
    assert!(out.is_error);
    let index = &out.data.as_ref().unwrap()["output_index"];
    assert_eq!(index["signals"]["compiler_error"]["lines"][0], 50001);
    assert_eq!(index["partial"], true);
    let omitted = out
        .text
        .find("diagnostic line(s) from that part follow")
        .expect("marker");
    let error = out
        .text
        .find("error[E0308]: mismatched types\n  --> src/lib.rs:7:5\n")
        .expect("the middle error survives");
    assert!(
        omitted < error && out.text.contains("[exit code: 101]"),
        "{}",
        &out.text[omitted..omitted + 300]
    );
    assert!(
        out.text.len() < BASH_HEAD + BASH_TAIL + BASH_DIAGNOSTICS + 300,
        "{}",
        out.text.len()
    );
}

#[cfg(target_os = "macos")]
fn alive(pid: i32) -> bool {
    // SAFETY: signal zero probes existence using scalar arguments, without delivering
    // a signal, including when the fixture PID no longer names a process.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[cfg(target_os = "macos")]
fn read_pid(dir: &Path, name: &str) -> i32 {
    fs::read_to_string(dir.join(name))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[cfg(target_os = "macos")]
#[test]
fn bash_timeout_kills_process_group_without_orphans() {
    if !sandboxed() {
        return;
    }
    let (dir, ws) = workspace();
    let started = Instant::now();
    let out = run(
        &ws,
        "bash",
        json!({"command": "sh -c 'echo $$ > bg.pid; exec sleep 30' & echo $$ > sh.pid; echo partial; until [ -s bg.pid ]; do sleep 0.01; done; sleep 30", "timeout": 3}),
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
    assert!(
        out.is_error && out.text.contains("timed out after 3s") && out.text.contains("partial"),
        "{}",
        out.text
    );
    assert_eq!(
        out.execution.status,
        Some(crate::tools::ToolStatus::Timeout)
    );
    assert_eq!(
        out.execution.effects,
        crate::tools::surface::outcome::Effects::Known,
        "a reaped timeout is an ordinary failure, not an uncertain effect that ends the turn"
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !alive(read_pid(dir.path(), "bg.pid")),
        "backgrounded child survived"
    );
    assert!(!alive(read_pid(dir.path(), "sh.pid")), "shell survived");
}

#[cfg(target_os = "macos")]
#[test]
fn bash_kills_background_jobs_when_command_returns() {
    if !sandboxed() {
        return;
    }
    let (dir, ws) = workspace();
    let started = Instant::now();
    let out = bash(
        &ws,
        "sh -c 'echo $$ > bg.pid; exec sleep 30' & until [ -s bg.pid ]; do sleep 0.01; done; echo done",
    );
    assert!(!out.is_error && out.text.contains("done"), "{}", out.text);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !alive(read_pid(dir.path(), "bg.pid")),
        "background job outlived the call"
    );
    // The harness cap wins over a larger requested timeout.
    let capped = execute(
        &ws,
        "bash",
        &json!({"command": "sleep 30", "timeout": 600}),
        1,
    );
    assert!(
        capped.text.contains("timed out after 1s"),
        "{}",
        capped.text
    );
    assert!(bash(&ws, "   ").is_error);
}

#[cfg(target_os = "macos")]
#[test]
fn bash_runs_python_and_git_when_homebrew_is_present() {
    if !sandboxed() {
        return;
    }
    let (_dir, ws) = workspace();
    let out = bash(
        &ws,
        "python3 -c 'import json, sys; print(json.dumps([6*7]))'",
    );
    assert!(
        !out.is_error && out.text.contains("[42]"),
        "python3: {}",
        out.text
    );
    let git = bash(
        &ws,
        "git init -q repo && cd repo && echo a > a && git add a && \
             git -c user.name=t -c user.email=t@example.com commit -q -m first && git log --oneline | wc -l",
    );
    assert!(
        !git.is_error && git.text.trim_start().starts_with('1'),
        "git: {}",
        git.text
    );
}

#[test]
fn streaming_output_precedes_result_and_has_bounded_chunks() {
    let (dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let events = parking_lot::Mutex::new(Vec::new());
    let on_output = |bytes: &[u8]| {
        assert!(bytes.len() <= 16 * 1024);
        assert!(
            !dir.path().join("finished").exists(),
            "output arrived only after command finished"
        );
        events
            .lock()
            .push(String::from_utf8_lossy(bytes).into_owned());
    };
    let output = bash_tool_streaming(
        &ws,
        &json!({
            "command": "printf 'early\\n'; sleep 0.3; touch finished"
        }),
        5,
        &on_output,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!output.is_error, "{}", output.text);
    // Pipe reads may split a single printf across callbacks. The callback above
    // checks that every chunk arrives before the command creates `finished`.
    assert_eq!(events.into_inner().concat(), "early\n");
    assert!(dir.path().join("finished").exists());
}

#[test]
fn complete_artifact_keeps_middle_of_large_binary_output() {
    let (_dir, ws) = workspace();
    let artifacts = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(artifacts.path()).unwrap();
    let ws = ws.without_sandbox().with_artifacts(store);
    let output = bash_tool_streaming(&ws, &json!({
        "command": "printf 'BEGIN\\n'; head -c 1048576 /dev/zero; printf '\\nMIDDLE\\n'; head -c 1048576 /dev/zero; printf '\\nEND\\n'"
    }), 10, &|_| {}, &AtomicBool::new(false)).unwrap();
    assert!(!output.is_error, "{}", output.text);
    assert!(!output.text.contains("MIDDLE"));
    let uri = output
        .text
        .lines()
        .find_map(|line| line.strip_prefix("[complete output: "))
        .unwrap()
        .trim_end_matches(']');
    let bytes = fs::read(
        artifacts
            .path()
            .join(uri.strip_prefix("artifact://").unwrap()),
    )
    .unwrap();
    assert_eq!(bytes.len(), 2 * 1048576 + b"BEGIN\n\nMIDDLE\n\nEND\n".len());
    assert!(bytes.starts_with(b"BEGIN\n") && bytes.ends_with(b"\nEND\n"));
    assert_eq!(&bytes[1048576 + 6..1048576 + 14], b"\nMIDDLE\n");
    assert!(output.text.len() < BASH_HEAD + BASH_TAIL + 400);
}

static SIGNAL_CANCEL: AtomicBool = AtomicBool::new(false);

extern "C" fn cancel_on_sigint(_: libc::c_int) {
    SIGNAL_CANCEL.store(true, Ordering::Release);
    // Lock-free and async-signal-safe: wakes the waiting shell loop immediately.
    crate::platform::wake::signal();
}

// Run in its own test process: installing SIGINT must not affect concurrent tests.
#[cfg(unix)]
#[test]
#[ignore]
fn sigint_shell_helper() {
    let root =
        std::env::var("DIAL_TEST_SHELL_SIGINT_ROOT").expect("launched by SIGINT regression test");
    let ws = Workspace::new(Path::new(&root)).unwrap().without_sandbox();
    // SAFETY: this isolated helper owns SIGINT handling for its process. sigaction
    // is initialized stack storage with a valid extern C handler and an empty mask;
    // the handler uses only an atomic store and the async-signal-safe wake path.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = cancel_on_sigint as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
    let output = bash_tool_streaming(
        &ws,
        &json!({
            "command": "sh -c 'echo $$ > bg.pid; exec sleep 30' & until [ -s bg.pid ]; do sleep 0.01; done; echo $$ > sh.pid; echo READY; wait"
        }),
        30,
        &|bytes| {
            if !bytes.is_empty() {
                fs::write(ws.root().join("ready"), b"ready").unwrap();
            }
        },
        &SIGNAL_CANCEL,
    )
    .unwrap();
    assert!(
        output.is_error && output.text.contains("cancelled"),
        "{}",
        output.text
    );
}

#[cfg(unix)]
#[test]
fn sigint_cancellation_kills_shell_and_process_group_promptly() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tools::exec::shell::tests::sigint_shell_helper",
            "--ignored",
        ])
        .env("DIAL_TEST_SHELL_SIGINT_ROOT", dir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !dir.path().join("ready").exists() {
        if Instant::now() >= deadline || child.try_wait().unwrap().is_some() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("SIGINT helper never produced live output");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let started = Instant::now();
    // SAFETY: child is our still-unreaped SIGINT helper, with a positive PID; kill
    // uses scalar arguments and targets that child, not this test runner's group.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("SIGINT did not promptly cancel the shell");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success(), "SIGINT helper failed: {status}");
    for name in ["sh.pid", "bg.pid"] {
        let pid: i32 = fs::read_to_string(dir.path().join(name))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        // SAFETY: kill with signal zero only probes these fixture PIDs and never
        // delivers a signal; it remains valid after the child has disappeared.
        while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_ne!(
            // SAFETY: another scalar-only existence probe; no signal is delivered.
            unsafe { libc::kill(pid, 0) },
            0,
            "{name} survived cancellation"
        );
    }
}

fn with_artifacts(minimize: bool) -> (tempfile::TempDir, Workspace, tempfile::TempDir) {
    let (dir, ws) = workspace();
    let artifacts = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(artifacts.path()).unwrap();
    let shell = crate::config::types::ShellConfig {
        minimize_output: minimize,
        ..Default::default()
    };
    let ws = ws
        .without_sandbox()
        .with_artifacts(store)
        .with_shell_config(&shell);
    (dir, ws, artifacts)
}

/// A fake `cargo` that prints build progress, so the filter is chosen by the command name alone.
fn fake_cargo(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = "#!/bin/sh\nfor i in $(seq 1 80); do echo \"   Compiling crate$i v1.0.$i\"; done\necho 'warning: unused variable'\necho 'error: boom' >&2\nexit 101\n";
    let path = dir.join("cargo");
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn fully_inline_output_drops_the_redundant_artifact_link_but_keeps_it_structured() {
    let (_dir, ws, _artifacts) = with_artifacts(false);
    let short = bash(&ws, "echo hi");
    assert!(short.text.contains("hi\n[exit code: 0]"), "{}", short.text);
    assert!(!short.text.contains("[complete output:"), "{}", short.text);
    let integrity = short.execution.output.as_ref().unwrap();
    assert!(integrity.artifact.is_some(), "{integrity:?}");
    let long = bash(&ws, "seq 1 200000");
    assert!(
        long.text.contains("[complete output: artifact://"),
        "{}",
        long.text
    );
}

#[test]
fn medium_source_dumps_stay_whole_on_bounded_inspections() {
    let (_dir, ws, _artifacts) = with_artifacts(false);
    for (command, bytes, code, whole) in [
        ("cat one.rs two.rs", 23 * 1024, 0, true),
        ("git diff", 24 * 1024, 0, true),
        ("cat one.rs", 24 * 1024 + 1, 0, false),
        (
            "cat one.rs; cat optional.md 2>/dev/null",
            23 * 1024,
            1,
            true,
        ),
        ("cat one.rs", 23 * 1024, 127, false),
        ("cargo build", 23 * 1024, 0, false),
    ] {
        let raw = format!("{}\n", "x".repeat(bytes - 1));
        let mut run = ForegroundRun::open(&ws).unwrap();
        run.capture.push(raw.as_bytes());
        run.spool
            .as_mut()
            .unwrap()
            .write_all(raw.as_bytes())
            .unwrap();
        run.eof = true;
        let out = run.finish(
            Foreground {
                command,
                ..foreground_fixture(&ws)
            },
            BackendExit {
                exit_code: Some(code),
                ..Default::default()
            },
        );
        assert_eq!(
            out.execution.process.as_ref().unwrap().exit_code,
            Some(code)
        );
        let integrity = out.execution.output.unwrap();
        assert_eq!(
            out.text.starts_with(&raw),
            whole,
            "{command} {bytes} {code}"
        );
        assert_eq!(integrity.presentation == Completeness::Complete, whole);
        assert_eq!(integrity.retention, Completeness::Complete);
        // Failures retain the artifact link even with a complete inline listing.
        assert_eq!(out.text.contains("[complete output:"), !whole || code != 0);
    }
}

#[test]
fn system_inline_link_preserves_command_text_and_raw_failure_or_lossy_output() {
    let (_dir, ws, _artifacts) = with_artifacts(false);
    let ws = ws.with_shell_backend(ShellBackend::System);
    let printed = "[complete output: artifact://raw]\n";
    for (suffix, keep_link) in [("true", false), ("exit 1", true), ("printf '\\377'", true)] {
        let out = bash(&ws, &format!("printf '%s' '{printed}'; {suffix}"));
        let uri = out.execution.output.unwrap().artifact.unwrap();
        assert!(out.text.starts_with(printed), "{suffix}: {}", out.text);
        assert_eq!(
            out.text.contains(&format!("[complete output: {uri}]")),
            keep_link,
            "{suffix}: {}",
            out.text
        );
    }
}

#[test]
fn child_exit_zero_cannot_hide_a_failed_session_exchange_or_timeout() {
    use crate::embedded_shell::state::{Exchange, State};

    let (_dir, ws, _artifacts) = with_artifacts(false);
    for interruption in [None, Some(Interruption::Timeout)] {
        // The seed alone is not a completed exchange. The reaped child can still
        // report zero, including when it races with the deadline.
        let seed = State::new(ws.root());
        let exchange = Exchange::new(ws.root(), &seed).unwrap();
        let mut sessions = std::collections::BTreeMap::from([("s".to_owned(), seed)]);
        let mut run = ForegroundRun::open(&ws).unwrap();
        run.eof = true;
        run.interruption = interruption;
        let out = run.finish(
            foreground_fixture(&ws),
            BackendExit {
                exit_code: Some(0),
                digest_clipped: true,
                session: Some(session::ForegroundSession {
                    name: "s",
                    sessions: &mut sessions,
                    exchange: &exchange,
                }),
                ..Default::default()
            },
        );
        assert!(sessions.is_empty());
        assert!(out.is_error);
        let process = out.process_outcome().unwrap();
        assert_eq!(process.exit_code, Some(0));
        assert_eq!(process.timed_out, interruption.is_some());
        assert!(process.output_complete);
        assert!(
            out.text.contains("[complete output: artifact://"),
            "{}",
            out.text
        );
    }
}

#[test]
fn embedded_output_link_agrees_with_capture_when_stopped_before_eof() {
    let (_dir, ws, _artifacts) = with_artifacts(false);
    for (interruption, eof, label) in [
        (Some(Interruption::Timeout), false, "partial"),
        (Some(Interruption::Cancelled), false, "partial"),
        (None, true, "complete"),
    ] {
        let mut run = ForegroundRun::open(&ws).unwrap();
        run.eof = eof;
        run.interruption = interruption;
        let out = run.finish(
            foreground_fixture(&ws),
            BackendExit {
                exit_code: eof.then_some(1),
                ..Default::default()
            },
        );
        assert_eq!(out.process_outcome().unwrap().output_complete, eof);
        let integrity = out.execution.output.unwrap();
        assert_eq!(integrity.capture == Completeness::Complete, eof);
        let uri = integrity.artifact.unwrap();
        assert!(
            out.text.contains(&format!("[{label} output: {uri}]")),
            "{}",
            out.text
        );
        assert!(!out.text.contains("output capture error"));
    }
}

#[test]
fn embedded_link_elision_requires_exact_complete_trailer() {
    let trailer = "[complete output: artifact://raw]\n";
    for (inline, elided, complete, minimized, suffix, omit) in [
        (40, 0, true, false, "", true),
        (39, 0, true, false, "", false),
        (40, 1, true, false, "", false),
        (40, 0, false, false, "", false),
        (40, 0, true, true, "", false),
        (40, 0, true, false, "warning", false),
    ] {
        let integrity = output_integrity(
            40,
            inline,
            Some(elided),
            Some("artifact://raw".into()),
            complete,
            minimized,
        );
        let original = format!("{trailer}{trailer}{suffix}");
        let mut text = original.clone();
        omit_inline_link(&mut text, trailer.len(), &integrity);
        assert_eq!(text, if omit { trailer } else { original.as_str() });
        assert_eq!(integrity.artifact.as_deref(), Some("artifact://raw"));
    }
}

#[test]
fn output_focus_selects_lines_without_changing_live_stream_or_raw_evidence() {
    use crate::runtime::execution::Completeness;
    let (_dir, base, _artifacts) = with_artifacts(false);
    let raw = "one\npick A\nthree\npick B\nfive\n";
    let command = format!("printf '%s' '{raw}'");
    for (name, backend) in unsandboxed_backends() {
        let ws = base.clone().with_shell_backend(backend);
        for (focus, expected, note) in [
            (
                json!({"head": 2}),
                "1: one\n2: pick A\n",
                "2 of 5 lines selected",
            ),
            (json!({"tail": 1}), "5: five\n", "1 of 5 lines selected"),
            (
                json!({"pattern": "^pick", "context": 1}),
                "1: one\n2: pick A\n3: three\n4: pick B\n5: five\n",
                "5 of 5 lines selected",
            ),
            (
                json!({"pattern": "^pick", "context": 1, "limit": 1}),
                "1: one\n2: pick A\n3: three\n",
                "more matches were not selected",
            ),
            (json!({"pattern": "^absent$"}), "", "0 of 5 lines selected"),
        ] {
            let live = std::sync::Mutex::new(Vec::new());
            let out = bash_tool_streaming(
                &ws,
                &json!({"command": command, "output": focus}),
                10,
                &|bytes| live.lock().unwrap().extend_from_slice(bytes),
                &AtomicBool::new(false),
            )
            .unwrap();
            assert!(!out.is_error, "{name}: {}", out.text);
            let (body, notes) = out.text.split_once("[output focus (").unwrap();
            assert_eq!(body, expected, "{name}: {focus}");
            assert!(
                notes.contains(note) && notes.contains("[exit code: 0]"),
                "{notes}"
            );
            let process = out.process_outcome().unwrap();
            assert_eq!(process.exit_code, Some(0));
            assert!(process.output_complete);
            let integrity = out.execution.output.unwrap();
            assert_eq!(integrity.capture, Completeness::Complete);
            assert_eq!(integrity.retention, Completeness::Complete);
            assert_eq!(integrity.presentation, Completeness::Partial);
            let uri = integrity.artifact.unwrap();
            assert!(
                notes.contains(&format!("[complete output: {uri}]")),
                "{notes}"
            );
            assert_eq!(
                ws.artifacts()
                    .unwrap()
                    .read_text(&uri, 1024)
                    .unwrap()
                    .as_deref(),
                Some(raw)
            );
            assert_eq!(live.into_inner().unwrap(), raw.as_bytes());
        }
    }
}

#[test]
fn clipped_sections_preserve_diagnostic_and_ambiguous_views() {
    let large = "a line of text\n".repeat(1500);
    for listing in [
        format!("=== one\n{large}=== two\nerror: broken\n=== three\n{large}"),
        format!("=== one\n{large}=== two\n{large}"),
        format!("=== one\n{large}=== two\n=== three\n{}", "💡".repeat(5000)),
    ] {
        let mut text = "original preview".to_string();
        assert!(!preview_sections(&listing, text.len(), &mut text));
        assert_eq!(text, "original preview");
    }
}

#[test]
fn clipped_sections_show_small_middle_files_and_retain_the_raw_output() {
    let (dir, ws, _artifacts) = with_artifacts(false);
    let ws = ws.with_shell_backend(ShellBackend::System);
    let large = "     1\tlong input line 💡\n".repeat(500);
    let raw = format!(
        "=== first.rs\n{large}=== small.rs\n     1\tfn important() {{}}\n=== last.rs\n{large}END\n"
    );
    fs::write(dir.path().join("listing"), &raw).unwrap();
    let out = bash(&ws, "cat listing");
    assert!(out.text.contains("=== small.rs\n     1\tfn important() {}"));
    assert!(out.text.starts_with("=== first.rs\n") && out.text.contains("=== last.rs\n"));
    assert!(out.text.contains("END\n") && out.text.contains("omitted"));
    assert!(out.text.len() <= BASH_HEAD + BASH_TAIL && !out.text.contains('\u{fffd}'));
    let integrity = out.execution.output.unwrap();
    assert_eq!(integrity.presentation, Completeness::Partial);
    let uri = integrity.artifact.unwrap();
    assert!(out.text.contains(&format!("[complete output: {uri}]")));
    assert_eq!(read_full_output(&ws, Some(&uri)).unwrap(), raw);
}

#[test]
fn output_focus_uses_the_omitted_middle_and_bounds_long_utf8_lines() {
    let (_dir, ws, _artifacts) = with_artifacts(false);
    let ws = ws.with_shell_backend(ShellBackend::System);
    let run = |command, focus| {
        bash_tool_streaming(
            &ws,
            &json!({"command": command, "output": focus}),
            10,
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    let middle = run("seq 1 10000", json!({"pattern": "^5000$", "context": 1}));
    assert!(!middle.is_error, "{}", middle.text);
    assert!(
        middle
            .text
            .starts_with("4999: 4999\n5000: 5000\n5001: 5001\n"),
        "{}",
        middle.text
    );
    let wide = format!("printf '%s' '{}'", "💡".repeat(5000));
    let wide = run(&wide, json!({"tail": 1}));
    assert!(!wide.is_error && wide.text.contains("view clipped at 16 KiB"));
    assert!(wide.text.len() < 17 * 1024 && !wide.text.contains('\u{fffd}'));
}

#[test]
fn output_focus_preserves_failures_and_never_matches_an_unretained_excerpt() {
    let (_dir, base, _artifacts) = with_artifacts(false);
    let (_no_store_dir, no_store) = workspace();
    for (name, backend) in unsandboxed_backends() {
        let reference = base.clone().with_shell_backend(backend);
        let no_store = no_store
            .clone()
            .with_shell_backend(backend)
            .without_sandbox();
        for (ws, command, code, evidence) in [
            (
                &reference,
                "printf 'wanted\\nreal failure\\n' >&2; exit 7",
                7,
                "real failure\n",
            ),
            (
                &reference,
                "printf 'Traceback (most recent call last):\\n'; true",
                0,
                "earlier output reports a failure",
            ),
            (
                &no_store,
                "printf 'wanted\\nother raw line\\n'",
                0,
                "other raw line\n",
            ),
        ] {
            let out = bash_tool_streaming(
                ws,
                &json!({"command": command, "output": {"pattern": "^wanted$"}}),
                10,
                &|_| {},
                &AtomicBool::new(false),
            )
            .unwrap();
            assert_eq!(out.is_error, code != 0, "{name}: {}", out.text);
            assert_eq!(out.process_outcome().unwrap().exit_code, Some(code));
            assert!(
                out.text.contains(evidence) && out.text.contains("output focus not applied"),
                "{name}: {}",
                out.text
            );
            assert!(!out.text.contains("lines selected"), "{name}: {}", out.text);
        }
    }
}

#[test]
fn output_focus_rejects_invalid_or_incompatible_requests_before_launch() {
    let (dir, ws) = workspace();
    let ws = ws
        .with_shell_backend(ShellBackend::System)
        .without_sandbox();
    let cases = [
        json!({"output": {"head": 1, "tail": 2}}),
        json!({"output": {"tail": 0}}),
        json!({"output": {"head": 1, "context": 1}}),
        json!({"output": {"pattern": "["}}),
        json!({"output": {"head": 1}, "trace": true}),
    ];
    for mut args in cases {
        args["command"] = json!("printf marker > unexpected");
        let out = bash_tool_streaming_with_adopter(
            &ws,
            &args,
            10,
            0,
            &|_| {},
            &AtomicBool::new(false),
            &|_: ForegroundJob| panic!("invalid request must not start a job"),
        );
        assert!(out.is_err(), "{args}");
        assert!(!dir.path().join("unexpected").exists(), "{args}");
    }
    // Over-cap numeric limits are clamped, check=true is permitted, and background=true ignores output.
    for tolerated in [
        json!({"output": {"tail": 201}}),
        json!({"output": {"pattern": ".", "limit": 101}}),
        json!({"output": {"head": 1}, "check": true}),
        json!({"output": {"head": 1}, "background": true}),
    ] {
        assert!(
            output_focus::Focus::parse(&tolerated).is_ok(),
            "{tolerated}"
        );
    }
    let args = json!({"command":"printf marker > unexpected", "output":{"head":1}, "pty":true});
    assert!(bash_tool_pty(&ws, &args, |_| panic!("must not start a terminal")).is_err());
}

#[cfg(unix)]
#[test]
fn minimized_output_keeps_status_diagnostics_and_a_raw_artifact() {
    let (dir, ws, artifacts) = with_artifacts(true);
    fake_cargo(dir.path());
    let command = "PATH=.:$PATH cargo build";
    let output = bash(&ws, command);
    assert!(output.is_error, "{}", output.text);
    assert!(
        !output.text.contains("Compiling crate7 "),
        "{}",
        output.text
    );
    for kept in [
        "warning: unused variable",
        "error: boom",
        "[exit code: 101]",
        "[output filtered (cargo): ",
    ] {
        assert!(output.text.contains(kept), "{kept}: {}", output.text);
    }
    let uri = output
        .text
        .lines()
        .find_map(|line| line.strip_prefix("[complete output: "))
        .expect("raw output artifact")
        .trim_end_matches(']');
    let raw = fs::read_to_string(
        artifacts
            .path()
            .join(uri.strip_prefix("artifact://").unwrap()),
    )
    .unwrap();
    assert!(raw.contains("Compiling crate7 v1.0.7") && raw.contains("error: boom"));
}

#[cfg(unix)]
#[test]
fn minimizing_can_be_turned_off_and_needs_an_artifact() {
    let (dir, ws, _artifacts) = with_artifacts(false);
    fake_cargo(dir.path());
    let output = bash(&ws, "PATH=.:$PATH cargo build");
    assert!(
        output.text.contains("Compiling crate7 v1.0.7"),
        "{}",
        output.text
    );
    assert!(!output.text.contains("[output filtered"));

    // Without an artifact store the raw output would be lost, so nothing is filtered.
    let (dir, ws) = workspace();
    fake_cargo(dir.path());
    let shell = crate::config::types::ShellConfig::default();
    let ws = ws.without_sandbox().with_shell_config(&shell);
    let output = bash(&ws, "PATH=.:$PATH cargo build");
    assert!(
        output.text.contains("Compiling crate7 v1.0.7"),
        "{}",
        output.text
    );
}

#[cfg(unix)]
#[test]
fn compound_commands_are_not_minimized() {
    let (dir, ws, _artifacts) = with_artifacts(true);
    fake_cargo(dir.path());
    let output = bash(&ws, "PATH=.:$PATH cargo build; true");
    assert!(
        output.text.contains("Compiling crate7 v1.0.7"),
        "{}",
        output.text
    );
}

#[test]
fn minimization_requires_a_complete_unclipped_capture() {
    let (_dir, ws, _artifacts) = with_artifacts(true);
    let body = "    Checking dependency v1.0.0\n".repeat(80);
    let mut text = format!("{body}[exit code: 101]\n[complete output: artifact://raw]\n");
    let original = text.clone();
    assert!(!minimize_body(
        &ws,
        "cargo clippy",
        body.len(),
        &mut text,
        false,
        None
    ));
    assert_eq!(text, original);
    assert!(minimize_body(
        &ws,
        "cargo clippy",
        body.len(),
        &mut text,
        true,
        None
    ));
    assert!(text.contains("[exit code: 101]"));
    assert!(!text.contains("Checking"));
}

#[test]
fn a_clipped_view_is_filtered_from_the_complete_artifact_output() {
    let (_dir, ws, _artifacts) = with_artifacts(true);
    let full = format!(
        "{}warning: unused import\ntest result: ok. 900 passed; 0 failed\n",
        (0..900)
            .map(|i| format!("test module::case_{i} ... ok\n"))
            .collect::<String>()
    );
    // The inline view is a head/tail cut of `full`; filtering it alone would hide the cut.
    let clipped = format!(
        "{}[... clipped ...]\n{}",
        &full[..2048],
        &full[full.len() - 2048..]
    );
    let mut text = format!("{clipped}[exit code: 0]\n[complete output: artifact://raw]\n");
    assert!(minimize_body(
        &ws,
        "cargo test",
        clipped.len(),
        &mut text,
        true,
        Some(&full)
    ));
    assert!(!text.contains("[... clipped ...]"));
    assert!(text.contains("[900 passing lines omitted"));
    assert!(text.contains("warning: unused import"));
    assert!(text.contains("test result: ok. 900 passed"));
    assert!(text.contains("[exit code: 0]"));

    // A filtered output still larger than the inline view keeps the head/tail view.
    let noisy = "warning: keep me\n".repeat(3000);
    let mut text = format!("{clipped}[exit code: 0]\n[complete output: artifact://raw]\n");
    let before = text.clone();
    assert!(!minimize_body(
        &ws,
        "cargo test",
        clipped.len(),
        &mut text,
        true,
        Some(&format!("{noisy}{full}"))
    ));
    assert_eq!(text, before);
}

#[test]
fn the_git_guard_refuses_before_anything_runs() {
    let (dir, ws) = workspace();
    let ws = ws.without_sandbox().with_shared_checkout(true);
    fs::write(dir.path().join("keep.txt"), "x").unwrap();
    let output = bash(&ws, "touch ran.txt && git clean -fd");
    assert!(output.is_error);
    assert!(output.text.contains("was not run"), "{}", output.text);
    assert!(!dir.path().join("ran.txt").exists());
    assert!(dir.path().join("keep.txt").exists());
    assert_eq!(
        crate::tools::ToolStatus::from_output(&output),
        crate::tools::ToolStatus::Blocked
    );
    // Not a shared checkout: the default policy leaves the command alone.
    let (_dir, plain) = workspace();
    let output = bash(&plain.without_sandbox(), "git clean -fd");
    assert!(!output.text.contains("was not run"), "{}", output.text);
}

#[test]
fn artifact_cap_is_reported_separately_from_capture() {
    use crate::runtime::execution::Completeness;
    let (_dir, ws) = workspace();
    let storage = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(storage.path())
        .unwrap()
        .with_limits(&crate::storage::artifact::ArtifactConfig {
            max_bytes: 8,
            head_bytes: 4,
        });
    let ws = ws.without_sandbox().with_artifacts(store);
    let out = bash(&ws, "printf 0123456789abcdef");
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.contains("[partial output: artifact://"),
        "{}",
        out.text
    );
    let integrity = out.execution.output.unwrap();
    assert_eq!(integrity.capture, Completeness::Complete);
    assert_eq!(integrity.retention, Completeness::Partial);
    assert_eq!(integrity.presentation, Completeness::Complete);
    assert_eq!(integrity.original_bytes, Some(16));
    assert_eq!(integrity.retained_bytes, Some(8));
    assert_eq!(integrity.omitted_bytes, Some(8));
}

const TERMINAL_DIAGNOSTIC: &str =
    "Error: This game requires an interactive terminal (TTY) to run curses.";

/// The launch facts a native shell's initial process reports; `None` when there is none.
fn launch_facts(output: &ToolOutput) -> Option<&Value> {
    output.data.as_ref()?.get("shell_launch")
}

fn launch(ws: &Workspace, command: &str, cancel: &AtomicBool) -> ToolOutput {
    bash_tool_streaming_with_adopter(
        ws,
        &json!({"command": command}),
        10,
        0,
        &|_: &[u8]| {},
        cancel,
        &|_job| Err("adoption not expected".into()),
    )
    .unwrap()
}

/// Every backend a unit test can run without a sandbox or the Dial host binary, labelled for failure messages.
fn unsandboxed_backends() -> Vec<(&'static str, ShellBackend)> {
    vec![("system", ShellBackend::System)]
}

#[cfg(unix)]
#[test]
fn scratch_write_hint_requires_a_diagnostic_for_an_external_tmp_write() {
    let workspace = Path::new("/private/tmp/worktree");
    for (diagnostic, hint_expected) in [
        ("mkdir: /tmp/scratch-dir: Read-only file system", true),
        (
            "cp: /project/input.bin -> /tmp/output.bin: No such file or directory",
            true,
        ),
        (
            "mv: input -> /tmp/worktree/output: Permission denied",
            false,
        ),
        (
            "cp: /tmp/input -> /project/output: No such file or directory",
            false,
        ),
        (
            "FileNotFoundError: [Errno 2] No such file or directory: '/tmp/copy'",
            true,
        ),
        (
            "OSError: [Errno 30] Read-only file system: '/tmp/cache'",
            true,
        ),
        (
            "PermissionError: [Errno 13] Permission denied: '/tmp/worktree/cache'",
            false,
        ),
        (
            "/usr/bin/mkdir: cannot create directory '/tmp/task output': Permission denied",
            true,
        ),
        (
            "touch: /private/tmp/scratch-file: Operation not permitted",
            true,
        ),
        (
            "mktemp: failed to create file via template ‘/tmp/scratch.XXXXXX’: Read-only file system",
            true,
        ),
        (
            "mkdir: /tmp/worktree/.tmp/failed: Read-only file system",
            false,
        ),
        ("mkdir: /tmp/../var/cache: Read-only file system", false),
        ("mkdir: /tmp-example/d: Read-only file system", false),
        ("mkdir: /var/tmp/d: Read-only file system", false),
        ("mkdir: /tmp/d: File exists", false),
        ("cat: /tmp/d: Permission denied", false),
        (
            "cp: cannot open '/tmp/source' for reading: Permission denied",
            false,
        ),
        (
            "mkdir: /tmp/d\nmkdir: /elsewhere: Operation not permitted",
            false,
        ),
        ("checking /tmp/d: Read-only file system", false),
    ] {
        assert_eq!(
            scratch_write_hint(workspace, diagnostic).is_some(),
            hint_expected,
            "{diagnostic}"
        );
    }
}

#[cfg(unix)]
#[test]
fn foreground_scratch_write_hint_keeps_the_exit_status_and_points_to_real_scratch() {
    let (_dir, ws) = workspace();
    let cancel = AtomicBool::new(false);
    let diagnostic = "mkdir: /tmp/scratch-dir: Read-only file system";
    for (name, backend) in unsandboxed_backends() {
        let ws = ws.clone().without_sandbox().with_shell_backend(backend);
        for exit in [0, 1] {
            let command = format!("printf '%s\\n' '{diagnostic}' >&2; exit {exit}");
            let out = launch(&ws, &command, &cancel);
            assert_eq!(
                out.process_outcome().unwrap().exit_code,
                Some(exit),
                "{name}"
            );
            assert_eq!(out.is_error, exit != 0, "{name}");
            assert!(out.text.contains(diagnostic), "{name}: {}", out.text);
            assert_eq!(
                out.text
                    .contains("[scratch: for temporary output, use \"$TMPDIR\""),
                exit != 0,
                "{name}: {}",
                out.text
            );
        }
        let out = launch(&ws, "mkdir -p \"$TMPDIR/scratch-dir\"", &cancel);
        assert!(!out.is_error, "{name}: {}", out.text);
        assert!(
            ws.root().join(SCRATCH_DIR).join("scratch-dir").is_dir(),
            "{name}"
        );
        fs::remove_dir(ws.root().join(SCRATCH_DIR).join("scratch-dir")).unwrap();
    }
}

#[test]
fn python_stdin_hint_only_supplies_the_missing_failing_line() {
    let (_dir, ws) = workspace();
    let command = "python3 - <<'PY'\ndef fail():\n    return 1 / 0\nfail()\nPY";
    let trace = "Traceback (most recent call last):\n  File \"<stdin>\", line 3, in <module>\n  File \"<stdin>\", line 2, in fail\nZeroDivisionError: division by zero\n";
    for code in [0, 1] {
        let mut run = ForegroundRun::open(&ws).unwrap();
        run.capture.push(trace.as_bytes());
        run.eof = true;
        let out = run.finish(
            Foreground {
                command,
                ..foreground_fixture(&ws)
            },
            BackendExit {
                exit_code: Some(code),
                ..Default::default()
            },
        );
        assert!(out.text.starts_with(trace));
        assert_eq!(out.text.contains("[<stdin>:2] return 1 / 0"), code == 1);
        assert!(!out.text.contains("fail()"));
    }
    for other in [
        trace.replace("<stdin>\", line 2", "lib.py\", line 2"),
        trace.replace("line 2", "line 4"),
        trace.replace("in fail\n", "in fail\n    return 1 / 0\n"),
    ] {
        assert_eq!(python_stdin_hint(command, &other), None, "{other}");
    }
    let long = command.replace("1 / 0", &"α".repeat(1000));
    assert!(python_stdin_hint(&long, trace).unwrap().chars().count() < 320);
}

#[test]
fn foreground_failure_source_preserves_exit_and_raw_output_across_backends() {
    let (_dir, ws) = workspace();
    let ws = ws.without_sandbox();
    std::fs::write(ws.root().join("broken.rs"), "fn broken() {}\n").unwrap();
    for (name, backend) in unsandboxed_backends() {
        let ws = ws.clone().with_shell_backend(backend);
        let cancel = AtomicBool::new(false);
        let command = "printf '%s\\n' 'broken.rs:1: error: fixture'; exit 7";
        let failed = launch(&ws, command, &cancel);
        assert_eq!(
            failed.process_outcome().unwrap().exit_code,
            Some(7),
            "{name}"
        );
        assert!(
            failed.text.contains("broken.rs:1: error: fixture"),
            "{name}"
        );
        assert!(!failed.text.contains("[broken.rs#"), "{name}");
        let source =
            crate::tools::code::diagnostics::failure_source(&ws, &failed, |_| true).unwrap();
        assert!(source.contains("\n1:fn broken() {}\n"), "{name}: {source}");
        let passed = launch(&ws, "echo 'broken.rs:1: error: fixture'", &cancel);
        assert!(
            crate::tools::code::diagnostics::failure_source(&ws, &passed, |_| true).is_none(),
            "{name}"
        );
    }
}

#[test]
fn foreground_surfaces_a_traceback_masked_by_a_later_command() {
    let (_dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let cancel = AtomicBool::new(false);
    let failing_step = "(printf '%s\\n' 'Traceback (most recent call last):' '  File \"check.py\", line 1, in <module>' 'ValueError: invalid input' >&2; exit 1)";
    let masked_step = format!("{failing_step}; echo done");
    let warning = "[exit 0 is the last step's status; earlier output reports a failure: Traceback (most recent call last):";
    for (name, backend) in unsandboxed_backends() {
        let ws = ws.clone().with_shell_backend(backend);
        let masked = launch(&ws, &masked_step, &cancel);
        assert_eq!(masked.process_outcome().unwrap().exit_code, Some(0));
        assert!(!masked.is_error, "{name}: {}", masked.text);
        assert!(masked.text.contains(warning), "{name}: {}", masked.text);

        let failed = launch(&ws, failing_step, &cancel);
        assert_eq!(failed.process_outcome().unwrap().exit_code, Some(1));
        assert!(failed.is_error, "{name}: {}", failed.text);
        assert!(!failed.text.contains(warning), "{name}: {}", failed.text);

        let passed = launch(&ws, "echo Traceback; echo done", &cancel);
        assert_eq!(passed.process_outcome().unwrap().exit_code, Some(0));
        assert!(!passed.is_error, "{name}: {}", passed.text);
        assert!(!passed.text.contains(warning), "{name}: {}", passed.text);
    }
}

#[test]
fn launch_zero_exit_after_terminal_diagnostic_preserves_exit_and_launch_facts() {
    // A curses program needs a real terminal on stdin and stdout, finds stdin at EOF, prints why
    // it cannot run, and exits 0. Each precondition fails with its own status, so a wrong launch
    // mode cannot hide behind the success exit.
    let command = format!(
        "if test -t 0 || test -t 1; then exit 91; fi; if read -r line; then exit 92; fi; echo '{TERMINAL_DIAGNOSTIC}'; exit 0"
    );
    let (_dir, base) = workspace();
    let base = base.without_sandbox();
    let cancel = AtomicBool::new(false);
    let mut ids = std::collections::HashSet::new();
    for interceptor in [false, true] {
        for (name, backend) in unsandboxed_backends() {
            let mut ws = base.clone().with_shell_backend(backend);
            if interceptor {
                ws = ws.with_bash_interceptor(
                    crate::config::tools::bash_interceptor::BashInterceptorConfig::default(),
                    vec!["read".into(), "bg".into()],
                );
            }
            let label = format!("{name} interceptor={interceptor}");
            let out = launch(&ws, &command, &cancel);
            assert!(!out.is_error, "{label}: {}", out.text);
            let id = out.data.as_ref().unwrap()["execution_id"].as_str().unwrap();
            assert!(ids.insert(id.to_owned()), "reused execution ID for {label}");
            assert!(
                out.text.contains(TERMINAL_DIAGNOSTIC),
                "{label}: {}",
                out.text
            );
            assert_eq!(
                out.execution.process.as_ref().and_then(|p| p.exit_code),
                Some(0),
                "{label}"
            );
            let facts = launch_facts(&out)
                .unwrap_or_else(|| panic!("{label}: no shell_launch: {}", out.text));
            assert_eq!(
                facts,
                &json!({"stdin": "eof", "output": "captured", "terminal_allocated": false}),
                "{label}"
            );
            assert_eq!(
                out.execution.shell_launch,
                Some(crate::runtime::execution::ShellLaunch {
                    stdin: crate::runtime::execution::ShellStdin::Eof,
                    terminal_allocated: false,
                    job: None,
                }),
                "{label}"
            );
            assert!(
                !out.text.contains("[shell launch:"),
                "{label}: {}",
                out.text
            );
        }
    }
}

#[test]
fn launch_nonzero_exit_is_a_failure_that_still_reports_launch_facts() {
    let (_dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let out = launch(&ws, "echo oops >&2; exit 3", &AtomicBool::new(false));
    assert!(
        out.is_error && out.text.contains("[exit code: 3]"),
        "{}",
        out.text
    );
    assert_eq!(
        out.execution.process.as_ref().and_then(|p| p.exit_code),
        Some(3)
    );
    assert!(launch_facts(&out).is_some(), "{}", out.text);
}

#[test]
fn launch_refused_or_cancelled_before_start_reports_no_launch_facts() {
    let (_dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let refused = launch(&ws, "npm run dev", &AtomicBool::new(false));
    assert!(
        refused.is_error && refused.text.contains("Command not started"),
        "{}",
        refused.text
    );
    assert!(launch_facts(&refused).is_none(), "{}", refused.text);
    assert!(refused.execution.shell_launch.is_none());
    let cancelled = launch(&ws, "echo never", &AtomicBool::new(true));
    assert!(
        cancelled.is_error && cancelled.text.contains("cancelled before command started"),
        "{}",
        cancelled.text
    );
    assert!(launch_facts(&cancelled).is_none(), "{}", cancelled.text);
    assert!(cancelled.execution.shell_launch.is_none());
    for output in [&refused, &cancelled] {
        assert!(
            output
                .data
                .as_ref()
                .and_then(|data| data.get("execution_id"))
                .is_none()
        );
    }
    assert_eq!(
        cancelled.execution.effects,
        crate::runtime::execution::Effects::None
    );
    assert_eq!(
        cancelled.execution.diagnostic.unwrap().code,
        crate::runtime::execution::DiagnosticCode::Cancelled
    );
}

#[test]
fn launch_adopted_background_output_reports_launch_facts_without_termination() {
    let (_dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let out = bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command": "sleep 5", "background": true}),
        0,
        0,
        &|_: &[u8]| {},
        &AtomicBool::new(false),
        &|_job| Ok("bg7".to_owned()),
    )
    .unwrap();
    assert!(out.text.contains("background job bg7"), "{}", out.text);
    assert_eq!(
        out.execution.shell_launch,
        Some(crate::runtime::execution::ShellLaunch {
            stdin: crate::runtime::execution::ShellStdin::Eof,
            terminal_allocated: false,
            job: Some("bg7".into()),
        })
    );
    assert_eq!(launch_facts(&out).unwrap()["job"], "bg7");
    assert!(out.execution.process.is_none());
}

#[cfg(unix)]
#[test]
fn a_command_past_the_threshold_keeps_running_when_no_background_owner_can_take_it() {
    struct Full;
    impl Adopter for Full {
        fn available(&self) -> bool {
            false
        }
        fn adopt(&self, _job: ForegroundJob) -> Result<String, String> {
            panic!("an unavailable adopter must never be handed the job")
        }
    }
    let (_dir, ws) = workspace();
    let ws = ws.without_sandbox();
    let output = bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command": "sleep 1.5; printf finished"}),
        10,
        1,
        &|_: &[u8]| {},
        &AtomicBool::new(false),
        &Full,
    )
    .unwrap();
    assert!(!output.is_error, "{}", output.text);
    assert!(output.text.contains("finished"), "{}", output.text);
    // Without an owner its own timeout still applies.
    let timed_out = bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command": "sleep 30"}),
        2,
        1,
        &|_: &[u8]| {},
        &AtomicBool::new(false),
        &Full,
    )
    .unwrap();
    assert!(
        timed_out.text.contains("timed out") || timed_out.is_error,
        "{}",
        timed_out.text
    );
}

#[test]
fn captured_output_never_splits_a_character_at_the_head_cut() {
    // Fits entirely: one box-drawing character straddles the head boundary.
    let mut capture = Capture::new();
    let mut bytes = vec![b'a'; BASH_HEAD - 1];
    bytes.extend_from_slice("─".repeat(200).as_bytes());
    capture.push(&bytes);
    let text = capture.finish();
    assert!(
        !text.contains('\u{FFFD}'),
        "replacement character in fully captured output"
    );
    // Larger than head + tail: both sides of the omission end on whole characters.
    let mut capture = Capture::new();
    capture.push(&vec![b'a'; BASH_HEAD - 1]);
    capture.push("é".repeat(BASH_TAIL * 2).as_bytes());
    let text = capture.finish();
    assert!(
        !text.contains('\u{FFFD}'),
        "replacement character around the omission"
    );
    assert!(text.contains("bytes of output omitted"));
}

#[test]
fn other_javascript_engines_are_not_node_launchers() {
    let bin = tempfile::tempdir().unwrap();
    let (_root, ws) = workspace();
    for name in ["bun", "deno"] {
        let path = bin
            .path()
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        fs::write(&path, "").unwrap();
        crate::platform::fs::set_mode(&path, 0o755).unwrap();
    }
    let guidance = interpreter_guidance_for(&ws, Some(bin.path().as_os_str()));
    assert!(guidance.contains("bun (not Node), deno (not Node)"));
    assert!(
        guidance
            .split_once("not found: ")
            .unwrap()
            .1
            .contains("node")
    );
}

#[test]
fn interpreter_guidance_lists_available_and_missing_helper_languages() {
    let bin = tempfile::tempdir().unwrap();
    let (_root, ws) = workspace();
    let install = |program: &str| {
        let file = bin
            .path()
            .join(format!("{program}{}", std::env::consts::EXE_SUFFIX));
        fs::write(&file, "").unwrap();
        crate::platform::fs::set_mode(&file, 0o755).unwrap();
    };
    install("perl");
    install("gcc");
    // A directory or a non-executable file cannot provide a helper runtime.
    fs::create_dir(bin.path().join("node")).unwrap();
    fs::write(bin.path().join("python3"), "").unwrap();
    let guidance = interpreter_guidance_for(&ws, Some(bin.path().as_os_str()));
    if crate::setup::deps::bundled_python::available() {
        // Builds that embed CPython offer it to bash instead of reporting python3 missing.
        assert!(
            guidance.contains("python3 (Dial's bundled CPython"),
            "{guidance}"
        );
        assert!(!guidance.contains("not found: python3"), "{guidance}");
        return;
    }
    assert!(
        guidance.contains("Shell PATH languages: perl, C compiler (gcc); not found: python3, node, ruby, go, rustc, java."),
        "{guidance}"
    );
    assert!(guidance.contains("Python-specific behavior"));
    install("python");
    let guidance = interpreter_guidance_for(&ws, Some(bin.path().as_os_str()));
    assert!(
        guidance.contains("python (unverified version; no python3 launcher)"),
        "{guidance}"
    );
    assert!(!guidance.contains("python3 (python)"), "{guidance}");
    let hidden = ws.with_protected_paths(&[bin.path().to_owned()]);
    let hidden_guidance = interpreter_guidance_for(&hidden, Some(bin.path().as_os_str()));
    assert!(
        hidden_guidance.contains("languages: none;"),
        "{hidden_guidance}"
    );
    let empty = interpreter_guidance_for(&hidden, None);
    assert!(
        empty.contains("Shell PATH languages: none; not found: python3"),
        "{empty}"
    );
}

/// A WAL database whose last transaction lives only in `main.db-wal`.
fn wal_database(dir: &std::path::Path) -> Vec<u8> {
    let db = rusqlite::Connection::open(dir.join("main.db")).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
         CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT);
         INSERT INTO items(name) VALUES ('a');
         PRAGMA wal_checkpoint(TRUNCATE);
         INSERT INTO items(name) VALUES ('b'),('c');",
    )
    .unwrap();
    fs::copy(dir.join("main.db"), dir.join("db.keep")).unwrap();
    let wal = fs::read(dir.join("main.db-wal")).unwrap();
    drop(db);
    let _ = fs::remove_file(dir.join("main.db-shm"));
    fs::rename(dir.join("db.keep"), dir.join("main.db")).unwrap();
    fs::write(dir.join("main.db-wal"), &wal).unwrap();
    wal
}

#[test]
fn failure_evidence_wal_guard_is_not_fooled_by_sql_or_listing() {
    let (dir, ws) = workspace();
    let wal = wal_database(dir.path());
    let damaged: Vec<u8> = wal.iter().map(|byte| byte ^ 19).collect();
    for path in ["main.db-wal", "with spaces.db-wal"] {
        fs::write(dir.path().join(path), &damaged).unwrap();
    }
    let cases = [
        "ls main.db-wal; sqlite3 main.db .tables",
        "sqlite3 main.db \"SELECT 'mode=ro'\"",
        "sqlite3 'with spaces.db' .schema",
        "echo .tables | sqlite3 main.db",
    ];
    assert_eq!(
        cases
            .iter()
            .filter(|cmd| sqlite_wal_guard(&ws, &json!({}), cmd).is_some())
            .count(),
        cases.len()
    );
}

#[cfg(not(windows))]
#[test]
fn wal_guard_inspects_the_scratch_copy_only_after_a_known_cd() {
    let (dir, ws) = workspace();
    let wal = wal_database(dir.path());
    let damaged: Vec<u8> = wal.iter().map(|b| b ^ 0x42).collect();
    fs::write(dir.path().join("main.db-wal"), &damaged).unwrap();
    let scratch = ws.root().join(SCRATCH_DIR);
    fs::create_dir_all(&scratch).unwrap();
    fs::copy(dir.path().join("main.db"), scratch.join("main.db")).unwrap();
    fs::write(scratch.join("main.db-wal"), wal).unwrap();
    let guard = |cmd: &str| sqlite_wal_guard(&ws, &json!({}), cmd).map(|(path, _)| path);
    for cmd in [
        r#"cd $TMPDIR && sqlite3 main.db "SELECT * FROM items ORDER BY id;" 2>&1 && echo "---count---" && sqlite3 main.db "SELECT count(*) FROM items;" 2>&1"#,
        r#"cd "$TMPDIR" && sqlite3 main.db .tables"#,
    ] {
        assert_eq!(guard(cmd), None, "{cmd}");
    }
    for cmd in [
        "cd '$TMPDIR' && sqlite3 main.db .tables",
        "cd $OTHER && sqlite3 main.db .tables",
        "cd $TMPDIR || sqlite3 main.db .tables",
        "cd $TMPDIR && cd .. && sqlite3 main.db .tables",
        "cd $TMPDIR && sqlite3 ../main.db .tables",
        "TMPDIR=. ; cd $TMPDIR && sqlite3 main.db .tables",
    ] {
        assert_eq!(guard(cmd), Some(ws.root().join("main.db-wal")), "{cmd}");
    }
    let query = "cd $TMPDIR && sqlite3 main.db .tables";
    assert!(sqlite_wal_guard(&ws, &json!({"session": "existing"}), query).is_some());
    #[cfg(unix)]
    {
        // SQLite follows a database symlink before choosing its sidecars.
        fs::remove_file(scratch.join("main.db")).unwrap();
        std::os::unix::fs::symlink("../main.db", scratch.join("main.db")).unwrap();
        assert_eq!(guard(query), Some(ws.root().join("main.db-wal")));
        fs::remove_file(scratch.join("main.db")).unwrap();
        fs::copy(dir.path().join("main.db"), scratch.join("main.db")).unwrap();
    }
    fs::write(scratch.join("main.db-wal"), damaged).unwrap();
    assert_eq!(guard(query), Some(scratch.join("main.db-wal")));
}

#[test]
fn a_writable_sqlite3_open_is_refused_before_it_can_destroy_a_damaged_wal() {
    let (dir, ws) = workspace();
    let original = wal_database(dir.path());
    let scrambled: Vec<u8> = original.iter().map(|b| b ^ 0x42).collect();
    fs::write(dir.path().join("main.db-wal"), &scrambled).unwrap();
    let guard = |command: &str| sqlite_wal_guard(&ws, &json!({"command": command}), command);

    for command in [
        "sqlite3 main.db 'SELECT count(*) FROM items;'",
        "cd . && sqlite3 -json main.db \"SELECT * FROM items\"; echo done",
        "ls; LC_ALL=C /usr/bin/sqlite3 file:main.db .tables",
    ] {
        let (_, message) = guard(command).unwrap_or_else(|| panic!("not refused: {command}"));
        assert!(message.contains("`main.db-wal`"), "{message}");
        assert!(message.contains("header NOT valid"), "{message}");
        assert!(message.contains("sqlite3 -readonly"), "{message}");
        assert!(message.contains("$TMPDIR"), "{message}");
        assert!(message.contains("XOR with 0x42"), "{message}");
        assert!(!message.contains("main.db-wal:bytes="), "{message}");
    }
    // Read-only opens, other programs and other databases run.
    for command in [
        "sqlite3 -readonly main.db 'SELECT 1'",
        "sqlite3 'file:main.db?mode=ro' 'SELECT 1'",
        "python3 -c 'import sqlite3'",
        "sqlite3 other.db 'SELECT 1'",
        "xxd main.db-wal",
        // An earlier step replaces or backs up the WAL, so the open is deliberate.
        "cp fixed.wal main.db-wal && sqlite3 main.db 'SELECT 1'",
        "cp /tmp/x/main.db-wal keep.wal; sqlite3 /tmp/x/main.db 'SELECT 1'",
    ] {
        assert_eq!(guard(command), None, "{command}");
    }
    // Through the bash tool the command never runs, so the WAL keeps its bytes.
    let out = crate::tools::execute(
        &ws,
        "bash",
        &json!({"command": "sqlite3 main.db 'SELECT 1'; rm main.db-wal"}),
        30,
    );
    assert!(
        out.is_error && out.text.starts_with("Blocked before running"),
        "{}",
        out.text
    );
    assert_eq!(out.data.unwrap()["error_kind"], "sqlite_wal_guard");
    assert_eq!(
        out.execution.preflight_input.as_deref(),
        Some(ws.root().join("main.db-wal").as_path())
    );
    assert_eq!(fs::read(dir.path().join("main.db-wal")).unwrap(), scrambled);

    // A recognizable mask with a torn frame must still block, without a recovery key.
    fs::write(
        dir.path().join("main.db-wal"),
        &scrambled[..scrambled.len() - 1],
    )
    .unwrap();
    let (_, message) = guard("sqlite3 main.db .tables").unwrap();
    assert!(!message.contains("0x42"), "{message}");
    assert!(message.contains("main.db-wal:bytes=0+64"), "{message}");

    // A valid, fully committed WAL is applied by SQLite rather than discarded.
    fs::write(dir.path().join("main.db-wal"), &original).unwrap();
    assert_eq!(guard("sqlite3 main.db 'SELECT 1'"), None);
}

#[cfg(not(windows))]
#[test]
fn strict_bash_path_holds_only_trusted_package_and_system_bins() {
    // The sandboxed PATH is built from fixed trusted directories, never from the inherited PATH.
    let (_dir, ws) = workspace();
    let path = bash_path_for(&ws);
    let trusted = [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/Library/Developer/CommandLineTools/usr/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
    ];
    for entry in path.split(':') {
        assert!(
            trusted.contains(&entry),
            "untrusted PATH entry {entry} in {path}"
        );
    }
    assert!(path.ends_with("/usr/bin:/bin:/usr/sbin:/sbin"), "{path}");
}

#[cfg(not(windows))]
#[test]
fn check_calls_suppress_advisory_bash_hints_but_preserve_blocks() {
    use crate::config::tools::bash_interceptor::{BashInterceptorConfig, InterceptMode};
    let (dir, base) = workspace();
    fs::write(dir.path().join("move.txt"), "g2g4\n").unwrap();

    let ws_hint = base.clone().without_sandbox().with_bash_interceptor(
        BashInterceptorConfig::default(),
        vec!["grep".into(), "read".into()],
    );
    let normal = bash_tool(&ws_hint, &json!({"command": "grep -qx g2g4 move.txt"}), 15).unwrap();
    assert!(normal.text.contains("[hint]"), "{}", normal.text);

    let checked = bash_tool(
        &ws_hint,
        &json!({"command": "grep -qx g2g4 move.txt", "check": true}),
        15,
    )
    .unwrap();
    assert!(!checked.is_error, "{}", checked.text);
    assert!(!checked.text.contains("[hint]"), "{}", checked.text);

    let trimmed_check = bash_tool(
        &ws_hint,
        &json!({"command": "cat move.txt | tail -n 1", "check": true}),
        15,
    )
    .unwrap();
    assert!(
        !trimmed_check.text.contains("[hint]"),
        "{}",
        trimmed_check.text
    );

    let ws_block = base.without_sandbox().with_bash_interceptor(
        BashInterceptorConfig {
            enabled: true,
            mode: InterceptMode::Block,
            patterns: None,
        },
        vec!["grep".into()],
    );
    let blocked = bash_tool(
        &ws_block,
        &json!({"command": "grep -qx g2g4 move.txt", "check": true}),
        15,
    )
    .unwrap();
    assert!(blocked.is_error, "{}", blocked.text);
}

#[cfg(not(windows))]
#[test]
fn repeated_lookup_hints_in_hint_mode_escalate_to_block() {
    use crate::config::tools::bash_interceptor::BashInterceptorConfig;
    let (dir, base) = workspace();
    fs::write(dir.path().join("notes.txt"), "alpha\nbeta\ngamma\n").unwrap();
    let ws = base.without_sandbox().with_bash_interceptor(
        BashInterceptorConfig::default(),
        vec!["read".into(), "grep".into()],
    );
    for attempt in 1..=2 {
        let out = bash_tool(&ws, &json!({"command": "grep -n alpha notes.txt"}), 15).unwrap();
        assert!(!out.is_error, "attempt {attempt}: {}", out.text);
        assert!(
            out.text.contains("[hint]"),
            "attempt {attempt}: {}",
            out.text
        );
    }
    let third = bash_tool(&ws, &json!({"command": "sed -n 1,2p notes.txt"}), 15).unwrap();
    assert!(third.is_error, "expected escalation block: {}", third.text);
    assert!(
        third.text.contains("Blocked after repeated hints:"),
        "{}",
        third.text
    );
}

#[cfg(not(windows))]
#[test]
fn lookup_commands_end_with_working_replacement_calls() {
    use crate::config::tools::bash_interceptor::BashInterceptorConfig;
    let (dir, base) = workspace();
    fs::create_dir_all(dir.path().join("src/deep")).unwrap();
    fs::write(dir.path().join("src/a.rs"), "one\nfn two() {}\nthree\n").unwrap();
    let ws = base.without_sandbox().with_bash_interceptor(
        BashInterceptorConfig::default(),
        vec!["grep".into(), "read".into()],
    );
    let command = "sed -n 2,3p ../a.rs | cut -c1-80; grep -n 'fn two()' ../a.rs | head -20";
    let args = json!({"command": command, "cwd": "src/deep"});
    let out = bash_tool(&ws, &args, 15).unwrap();
    assert!(!out.is_error, "{}", out.text);
    let line = out.text.lines().last().unwrap();
    // Paths are resolved from `cwd`, so the calls work from the workspace root.
    assert!(line.contains(r#""paths":["src/a.rs:2-3"]"#), "{line}");
    assert!(line.contains(r#""path":"src/a.rs""#), "{line}");
    assert!(!out.text.contains("only hides lines"), "{}", out.text);
    let read = run(&ws, "read", json!({"paths": ["src/a.rs:2-3"]}));
    assert!(read.text.contains("fn two() {}"), "{}", read.text);
    let found = run(
        &ws,
        "grep",
        json!({"pattern": r"fn two\(\)", "path": "src/a.rs", "limit": 20}),
    );
    assert!(found.text.contains("fn two() {}"), "{}", found.text);

    // A shell session may be in another directory, so it keeps the general line without calls.
    let command = "cat src/a.rs | cut -c1-80";
    let out = bash_tool(&ws, &json!({"command": command, "session": "s"}), 15).unwrap();
    let line = out.text.lines().last().unwrap();
    assert!(line.starts_with("[hint] Use `read`"), "{}", out.text);
    assert!(!line.contains("src/a.rs"), "{line}");
    // A check stays free of advice.
    let out = bash_tool(&ws, &json!({"command": command, "check": true}), 15).unwrap();
    assert!(!out.text.contains("[hint]"), "{}", out.text);

    let command = "cat src/a.rs | head -20";
    let mut out = bash_tool(&ws, &json!({ "command": command }), 15).unwrap();
    assert!(out.text.contains("[hint] This lookup"), "{}", out.text);
    strip_advisory_hint(&ws, command, &mut out);
    assert!(!out.text.contains("[hint]"), "{}", out.text);
}

#[test]
fn offered_shell_schema_omits_only_options_this_host_cannot_run() {
    use crate::config::types::ShellConfig;
    let offered = |shell: &ShellConfig| {
        let mut schema = crate::tools::schemas(&["bash"], crate::tools::EditMode::Hashline)
            .unwrap()
            .remove(0);
        hide_unavailable_parameters(&mut schema, shell);
        schema["function"]["parameters"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    let has = |names: &[String], name: &str| names.iter().any(|n| n == name);
    let mut shell = ShellConfig::default();
    let default = offered(&shell);
    assert!(has(&default, "command") && has(&default, "pty"));
    if cfg!(feature = "embedded-shell") {
        assert!(has(&default, "session"));
        assert!(!has(&default, "trace"), "trace needs the system backend");
    }
    shell.no_pty = true;
    assert!(!has(&offered(&shell), "pty"));
    #[cfg(unix)]
    {
        shell.backend = ShellBackend::System;
        let system = offered(&shell);
        assert!(!has(&system, "session"));
        assert_eq!(has(&system, "trace"), cfg!(target_os = "linux"));
    }
}
