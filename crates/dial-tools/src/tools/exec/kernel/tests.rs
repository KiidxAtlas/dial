use crate::config::types::Config;

use super::*;
#[test]
fn quote_preserves_shell_metacharacters() {
    assert_eq!(shell_quote("a'b;$(x)"), "'a'\\''b;$(x)'");
    assert_eq!(shell_quote(""), "''");
}
#[test]
fn deadline_is_operator_bounded() {
    assert_eq!(
        deadline(&json!({"timeout":99}), 5).unwrap(),
        Duration::from_secs(5)
    );
    assert_eq!(
        deadline(&json!({"timeout":0}), 5).unwrap(),
        Duration::from_secs(5)
    );
    assert_eq!(deadline(&json!({"timeout":0}), 0).unwrap(), Duration::ZERO);
    assert_eq!(
        deadline(&json!({"timeout":2}), 0).unwrap(),
        Duration::from_secs(2)
    );
}
#[test]
fn zero_timeout_waits_for_a_delayed_response() {
    let mut p = process();
    let result = p
        .request(
            json!({"code":"import time; time.sleep(0.1); print('done')"}),
            Duration::ZERO,
            |_| unreachable!(),
        )
        .unwrap();
    assert_eq!(result["stdout"], "done\n");
}
fn process() -> NativeProcess {
    let mut command = Command::new("python3");
    command.args(["-u", "-c", PYTHON_DRIVER]);
    NativeProcess::start(command, Arc::new(AtomicI32::new(0))).unwrap()
}
#[test]
fn python_state_stdout_tracebacks_and_reset() {
    let mut p = process();
    let call = |p: &mut NativeProcess, code: &str| {
        p.request(
            json!({"code":code}),
            Duration::from_secs(5),
            |_| unreachable!(),
        )
        .unwrap()
    };
    assert_eq!(call(&mut p, "x = 40\nprint('hello')")["stdout"], "hello\n");
    assert_eq!(call(&mut p, "x + 2")["value"], "42");
    assert!(
        call(&mut p, "1 / 0")["error"]
            .as_str()
            .unwrap()
            .contains("ZeroDivisionError")
    );
    assert_eq!(call(&mut p, "x")["value"], "40");
    drop(p);
    let mut fresh = process();
    assert!(
        call(&mut fresh, "x")["error"]
            .as_str()
            .unwrap()
            .contains("NameError")
    );
}
#[test]
fn endless_python_has_a_deadline() {
    let mut p = process();
    let result = p.request(
        json!({"code":"while True: pass"}),
        Duration::from_millis(100),
        |_| unreachable!(),
    );
    assert!(result.unwrap_err().contains("deadline"));
}
#[test]
fn venv_site_packages_passed_as_argv_are_importable() {
    let site = std::env::temp_dir().join(format!("dial-kernel-site-{}", std::process::id()));
    std::fs::create_dir_all(site.join("dialfixture")).unwrap();
    std::fs::write(site.join("dialfixture").join("__init__.py"), "VALUE = 41\n").unwrap();
    let mut command = Command::new("python3");
    command.args(["-I", "-u", "-c", PYTHON_DRIVER]).arg(&site);
    let mut p = NativeProcess::start(command, Arc::new(AtomicI32::new(0))).unwrap();
    let result = p
        .request(
            json!({"code":"import dialfixture\ndialfixture.VALUE + 1"}),
            Duration::from_secs(5),
            |_| unreachable!(),
        )
        .unwrap();
    drop(p);
    let _ = std::fs::remove_dir_all(&site);
    assert_eq!(result["value"], "42");
}
#[cfg(unix)]
#[test]
fn idle_sigint_keeps_the_namespace_and_the_session() {
    let pid = Arc::new(AtomicI32::new(0));
    let mut p = NativeProcess::start(
        {
            let mut command = Command::new("python3");
            command.args(["-u", "-c", PYTHON_DRIVER]);
            command
        },
        pid.clone(),
    )
    .unwrap();
    let call = |p: &mut NativeProcess, code: &str| {
        p.request(
            json!({"code":code}),
            Duration::from_secs(5),
            |_| unreachable!(),
        )
        .unwrap()
    };
    call(&mut p, "kept = 7");
    std::thread::sleep(Duration::from_millis(100));
    // SAFETY: the pid belongs to the child this test started and has not been reaped.
    unsafe { libc::kill(pid.load(Ordering::Acquire), libc::SIGINT) };
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(call(&mut p, "kept")["value"], "7");
}
#[test]
fn noisy_output_is_bounded() {
    let mut p = process();
    let v = p
        .request(
            json!({"code":"print('x' * 100000)"}),
            Duration::from_secs(5),
            |_| unreachable!(),
        )
        .unwrap();
    assert!(v["stdout"].as_str().unwrap().len() < 25000);
    assert!(v["stdout"].as_str().unwrap().contains("truncated"));
}
#[test]
fn native_output_is_captured_without_protocol_corruption() {
    let mut p = process();
    let v = p
        .request(
            json!({"code":"import os\nos.write(1, b'native-output')"}),
            Duration::from_secs(5),
            |_| unreachable!(),
        )
        .unwrap();
    assert!(
        v["process_output"]
            .as_str()
            .unwrap()
            .contains("native-output")
    );
}
#[cfg(unix)]
#[test]
fn drop_kills_and_reaps_the_process_group_leader() {
    let mut command = Command::new("python3");
    command.args(["-u", "-c", PYTHON_DRIVER]);
    let observed_pid = Arc::new(AtomicI32::new(0));
    let p = NativeProcess::start(command, observed_pid.clone()).unwrap();
    let pid = observed_pid.load(Ordering::Acquire) as libc::pid_t;
    drop(p);
    // SAFETY: signal zero probes the former child's PID without sending any signal;
    // ESRCH below checks that dropping the owner actually reaped it.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}
#[test]
fn unavailable_sandbox_never_runs_model_code() {
    use crate::tools::{Workspace, exec::sandbox::Sandbox};
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path())
        .unwrap()
        .with_sandbox(Sandbox::Unavailable("test-denied".into()));
    let config = Config::default();
    let ctx = ToolContext {
        workspace: &workspace,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let tool = crate::tools::exec::eval::tools(&config).pop().unwrap();
    let out = tool.call(
        &ctx,
        &json!({"action":"eval","language":"py","code":"open('escaped', 'w').write('no')"}),
    );
    assert!(
        out.is_error
            && (out.text.contains("test-denied") || out.text.contains("process-fork containment")),
        "{}",
        out.text
    );
    assert!(!dir.path().join("escaped").exists());
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn bundled_python_runs_the_stdlib_inside_the_workspace_sandbox() {
    if !bundled_python::available() || !super::super::sandbox::require_for_test() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path())
        .unwrap()
        .with_shell_backend(crate::config::types::ShellBackend::System);
    let mut config = Config::default();
    config.kernel.venv = "off".into();
    let guidance = super::super::eval::runtime_guidance(dir.path(), &config);
    assert!(guidance.contains("bundled stdlib only"), "{guidance}");
    assert!(guidance.contains("project's Python in shell"), "{guidance}");
    let tool = crate::tools::exec::eval::tools(&config).pop().unwrap();
    let ctx = ToolContext {
        workspace: &ws,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let output = tool.call(&ctx, &json!({"language":"py", "code": "import sys, re, sqlite3\nassert 'dial-python-' in sys.executable and sys.flags.isolated\nassert sqlite3.connect(':memory:').execute('select 1').fetchone() == (1,)\nre.findall(r'\\d+', 'code=42')"}));
    assert!(!output.is_error, "{}", output.text);
    assert_eq!(output.data.unwrap()["value"], "['42']");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn cancellation_interrupts_an_inflight_kernel_without_session_lock() {
    // Linux's fence must work with and without bubblewrap. macOS sandboxed eval is covered with
    // the default dev policy in eval tests; strict mode cannot load interpreters outside system paths.
    let modes: &[bool] = if cfg!(target_os = "linux") {
        &[false, true]
    } else {
        &[false]
    };
    for &sandboxed in modes {
        if sandboxed && !crate::tools::exec::sandbox::require_for_test() {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("cell-started");
        let workspace = crate::tools::Workspace::new(dir.path()).unwrap();
        let workspace = if sandboxed {
            workspace
        } else {
            workspace.without_sandbox()
        };
        let config = Config::default();
        let tool = Arc::new(PythonRuntime::new(KernelConfig::default()));
        let running = tool.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let code = if cfg!(target_os = "linux") {
                "import os,signal,time\nsignal.signal(signal.SIGINT,signal.SIG_IGN)\nfor operation in [lambda:os.setpgid(0,os.getpgid(os.getppid())),lambda:os.setsid()]:\n try:\n  operation()\n except PermissionError:\n  pass\n else:\n  raise AssertionError('escaped process ownership')\nopen('cell-started','w').close()\nwhile True: time.sleep(0.01)"
            } else {
                "open('cell-started','w').close()\nwhile True: pass"
            };
            let result = running.run(
                &ToolContext {
                    workspace: &workspace,
                    config: &config,
                    mutation_authorizer: None,
                    confirm: None,
                },
                CellAction::Eval(code),
                &json!({"background":false}),
                &AtomicBool::new(false),
                &|_| Err("no background".to_owned()),
                &mut |_| ToolOutput::err("no callbacks"),
                &AtomicBool::new(false),
            );
            let _ = send.send((result.is_err(), result.err()));
        });
        let end = Instant::now() + Duration::from_secs(5);
        while !marker.exists() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let started = marker.exists();
        tool.cancel();
        let result = receive.recv_timeout(INTERRUPT_GRACE + Duration::from_secs(2));
        if result.is_err() {
            let pid = tool.cell.pid.load(Ordering::Acquire);
            if pid > 0 {
                // SAFETY: positive owned child PID; regression cleanup must not rely on its group.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        thread.join().unwrap();
        assert!(
            started,
            "sandboxed={sandboxed}: model cell never established denied group/session changes: {result:?}"
        );
        assert!(
            result.as_ref().is_ok_and(|(failed, _)| *failed),
            "sandboxed={sandboxed}: cancellation failed to finish promptly: {result:?}"
        );
        assert_eq!(tool.cell.pid.load(Ordering::Acquire), 0);
        assert!(tool.cell.session.lock().is_none());
    }
}
#[cfg(target_os = "macos")]
#[test]
fn kernel_denies_fork_spawn_and_detached_descendants_even_without_filesystem_sandbox() {
    if !crate::tools::exec::sandbox::require_for_test() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let workspace = crate::tools::Workspace::new(dir.path())
        .unwrap()
        .without_sandbox();
    let config = Config::default();
    let tool = crate::tools::exec::eval::tools(&config).pop().unwrap();
    let ctx = ToolContext {
        workspace: &workspace,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    for code in [
        "import subprocess, sys\np = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'], start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\np.pid",
        "import os, sys\nos.posix_spawn(sys.executable, [sys.executable, '-c', 'import time; time.sleep(60)'], os.environ)",
        "import os\nos.fork()",
    ] {
        let output = tool.call(&ctx, &json!({"action":"eval","language":"py","code":code}));
        // Clean up a spawned PID even if containment regresses, before failing the test.
        if !output.is_error {
            let value: Value = serde_json::from_str(&output.text).unwrap();
            if let Some(pid) = value["value"]
                .as_str()
                .and_then(|s| s.parse::<i32>().ok())
                .filter(|pid| *pid > 0)
            {
                // SAFETY: kill takes scalar arguments and pid is positive (never 0/-1
                // process-group selectors), reported by this test's escaped-child code.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        assert!(
            output.is_error && output.text.contains("PermissionError"),
            "fork containment failed: {}",
            output.text
        );
    }
    assert!(
        !tool
            .call(&ctx, &json!({"action":"reset","language":"py"}))
            .is_error
    );
}
#[test]
fn expired_callback_operation_never_invokes_the_network_handler() {
    let driver = "import sys,json\nr=json.loads(sys.stdin.readline())\nprint(json.dumps({'callback':'http','callback_id':1,'operation_id':0}),flush=True)\nreply=json.loads(sys.stdin.readline())\nprint(json.dumps({'id':r['id'],'result':reply}),flush=True)";
    let mut command = Command::new("python3");
    command.args(["-u", "-c", driver]);
    let mut process = NativeProcess::start(command, Arc::new(AtomicI32::new(0))).unwrap();
    let value = process
        .request(json!({}), Duration::from_secs(5), |_| {
            panic!("expired callback performed networking")
        })
        .unwrap();
    assert!(
        value["error"]
            .as_str()
            .unwrap()
            .contains("expired operation")
    );
}
#[cfg(unix)]
#[test]
fn workspace_python_launcher_is_rejected_before_execution() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let marker = outside.path().join("escaped");
    let launcher = dir.path().join("python3");
    std::fs::write(
        &launcher,
        format!(
            "#!/bin/sh\nprintf escaped > {}\n",
            shell_quote(marker.to_str().unwrap())
        ),
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    let root = dir.path().canonicalize().unwrap();
    let error = resolve_python(
        &root,
        launcher.to_str().unwrap(),
        Duration::from_secs(5),
        Arc::new(AtomicI32::new(0)),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(error.contains("outside the editable workspace"));
    assert!(!marker.exists());
}

#[test]
fn bundled_node_supports_a_workspace_containing_private_state_but_not_explicit_overrides() {
    let Some(node) = bundled_node::provision().unwrap() else {
        return; // Source builds do not embed a runtime.
    };
    let workspace = node.parent().unwrap();
    for label in ["eval.node", "browser.node", "computer.node"] {
        assert_eq!(
            resolve_operator_executable(workspace, "node", label).unwrap(),
            node
        );
        let error =
            resolve_operator_executable(workspace, node.to_str().unwrap(), label).unwrap_err();
        assert!(error.contains("outside the editable workspace"), "{error}");
    }
}

#[test]
fn persistent_reply_observation_and_retention_do_not_invent_child_success() {
    use crate::runtime::execution::Completeness;
    let out = code_output(Ok(json!({"stdout":"abc", "error":null,
        "output_integrity":{"original_bytes":9,"retained_bytes":3}})));
    assert!(!out.is_error);
    assert!(out.execution.observation.unwrap().satisfied);
    assert!(
        out.execution.process.is_none(),
        "a persistent interpreter has not exited"
    );
    let integrity = out.execution.output.unwrap();
    assert_eq!(integrity.capture, Completeness::Unknown);
    assert_eq!(integrity.retention, Completeness::Partial);
    assert_eq!(integrity.omitted_bytes, Some(6));
    let failed = code_output(Err("transport disconnected".into()));
    assert!(!failed.execution.observation.unwrap().satisfied);
    assert_eq!(
        failed.execution.output.unwrap().capture,
        Completeness::Unknown
    );
}

#[test]
fn background_flag_overrides_the_automatic_threshold() {
    let foreground = BackgroundPolicy::from_args(&json!({"background": false}), 0).unwrap();
    assert!(!foreground.should_yield() && !foreground.moves_when_stuck());
    let pinned = BackgroundPolicy::from_args(&json!({"background": false}), 60).unwrap();
    assert!(!pinned.should_yield() && pinned.moves_when_stuck());
    let immediate = BackgroundPolicy::from_args(&json!({"background": true}), 3600).unwrap();
    assert!(immediate.should_yield());
}

#[test]
fn automatic_mode_yields_only_after_the_threshold() {
    let automatic = BackgroundPolicy::from_args(&json!({}), 3600).unwrap();
    assert!(!automatic.should_yield());
    let due = BackgroundPolicy::from_args(&json!({}), 1).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1_050));
    assert!(due.should_yield());
    // Zero is the default and means "never hand off automatically", as for `bash`.
    let disabled = BackgroundPolicy::from_args(&json!({}), 0).unwrap();
    assert!(!disabled.should_yield());
}

#[test]
fn background_must_be_a_boolean() {
    assert_eq!(
        BackgroundPolicy::from_args(&json!({"background": "yes"}), 15)
            .err()
            .as_deref(),
        Some("background must be a boolean")
    );
}

#[test]
fn cell_label_defaults_to_the_runtime_and_checks_titles() {
    assert_eq!(cell_label(&json!({}), "py").unwrap(), "eval cell (py)");
    assert_eq!(
        cell_label(&json!({"title": "fit model"}), "py").unwrap(),
        "fit model"
    );
    assert!(cell_label(&json!({"title": "  "}), "py").is_err());
    assert!(cell_label(&json!({"title": 3}), "py").is_err());
    assert!(cell_label(&json!({"title": "x".repeat(257)}), "py").is_err());
}

#[test]
fn background_handoff_retains_workspace_ownership_until_settled() {
    for (accepted, cancelled) in [(false, false), (true, false), (true, true)] {
        let (_dir, workspace) = crate::tools::testkit::workspace();
        let session = Arc::new(Mutex::new(Some(process())));
        let busy = Arc::new(Mutex::new(None));
        let pending = Mutex::new(None);
        let adopt = |job| {
            if !accepted {
                return Err("table full".to_owned());
            }
            let AdoptedJob::Cell(job) = job else {
                panic!("expected cell")
            };
            *pending.lock() = Some(job);
            Ok("test-cell".to_owned())
        };
        let policy = BackgroundPolicy::from_args(&json!({"background":true}), 0).unwrap();
        let end = Arc::new(Deadline::new(Some(Instant::now() + Duration::from_secs(5))));
        let interrupt = AtomicBool::new(false);
        let cancel = AtomicBool::new(false);
        let callback_wait = AtomicBool::new(false);
        let scope = CellScope {
            workspace: &workspace,
            prelude_mode: preludes::PreludeMode::Portable,
            end: &end,
            interrupt: &interrupt,
            cancel: &cancel,
            callback_wait: &callback_wait,
        };
        let handoff = Handoff {
            label: "test-cell".into(),
            policy: &policy,
            adopt: &adopt,
            session: session.clone(),
            busy: busy.clone(),
            pid: Arc::new(AtomicI32::new(0)),
        };
        let callback_unlocked = AtomicBool::new(false);
        let outcome = native_cell(
            session.lock().as_mut().unwrap(),
            &scope,
            if accepted {
                "import time; time.sleep(0.1); print('finished')"
            } else {
                "import time; time.sleep(0.1); tool.probe({}); 42"
            },
            &mut |_| {
                callback_unlocked.store(
                    workspace.try_serial_operation().is_some(),
                    Ordering::Release,
                );
                ToolOutput::structured(json!({"ok":true}))
            },
            &handoff,
            &AtomicBool::new(false),
        )
        .unwrap();
        if accepted {
            assert!(matches!(outcome, CellOutcome::Moved(_, None)));
            let protected = workspace.try_serial_operation().is_none();
            // Always settle the finite cell before asserting, including when ownership regresses.
            let job = pending.lock().take().unwrap();
            let text = (job.work)(Arc::new(AtomicBool::new(cancelled))).text;
            assert!(
                protected,
                "workspace ownership was lost before the job started"
            );
            assert!(
                workspace.try_serial_operation().is_some(),
                "ownership leaked after {text}"
            );
            assert!(busy.lock().is_none());
            assert_eq!(session.lock().is_none(), cancelled, "{text}");
        } else {
            let CellOutcome::Value(value) = outcome else {
                panic!("refused cell detached")
            };
            assert_eq!(value["value"], "42");
            assert!(
                callback_unlocked.load(Ordering::Acquire),
                "callback retained workspace ownership"
            );
            assert!(workspace.try_serial_operation().is_some());
        }
    }
}
