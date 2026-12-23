use super::*;

#[test]
fn background_only_distinguishes_accessibility_from_input() {
    let window = json!({"method":"window","args":["7"]});
    let element = json!({"method":"ref","args":["e1"]});
    let press = json!({"method":"press"});
    for (chain, allowed) in [
        (json!([window,{"method":"ax"}]), true),
        (json!([element, press]), true),
        (json!([window,element,{"method":"setValue"}]), true),
        (json!([press]), false),
        (json!([window, press]), false),
        (json!([{"method":"display"},press]), false),
        (json!([element,{"method":"focus"}]), false),
        (
            json!([element,{"method":"activate","args":[{"fallback":"click"}]}]),
            false,
        ),
        (
            json!([element,{"method":"perform","args":["raise"]}]),
            false,
        ),
        (json!([window,{"method":"raise"}]), false),
        (json!([window,{"method":"bringToCurrentSpace"}]), false),
        (json!([window,{"method":"click","args":[1,2]}]), false),
        (json!([{"method":"control.acquire"}]), false),
        (json!([{"method":"apps.open"}]), false),
        (json!([{"method":"clipboard.read"}]), false),
        (json!([{"method":"clipboard.write"}]), false),
    ] {
        let action = parse_action(&json!({"action":"call","chain":chain})).unwrap();
        assert_eq!(check_background_action(&action).is_ok(), allowed, "{chain}");
    }
    for method in ["act.press", "act.fill"] {
        let mut options = json!({"elementRef":"e1","value":"text"});
        let check = |args: &Value| {
            let action = parse_action(&json!({"action":"call","chain":[
                window,{"method":method,"args":[args]}
            ]}))
            .unwrap();
            check_background_action(&action).is_ok()
        };
        assert!(check(&options));
        for key in ["takeover", "useKeyboard", "keyChord", "menuPath"] {
            options[key] = match key {
                "menuPath" | "keyChord" => json!(["a"]),
                _ => json!(true),
            };
            assert!(!check(&options), "{method} {key}");
            options.as_object_mut().unwrap().remove(key);
        }
    }
}

#[test]
fn background_first_allows_fallback_unless_strict_mode_is_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = crate::tools::Workspace::new(dir.path()).unwrap();
    let tool = Computer {
        session: Arc::new(ComputerSession::new(current_cwd())),
    };
    let context = ToolContext {
        workspace: &workspace,
        config: &Config::default(),
        mutation_authorizer: None,
        confirm: None,
    };
    // A closed session distinguishes dispatch from policy refusal without real input.
    assert!(!tool.call(&context, &json!({"action":"close"})).is_error);
    let strict = ToolContext {
        config: &Config {
            computer_background_only: true,
            ..Config::default()
        },
        ..context
    };
    for args in [
        json!({"action":"run","code":"return 1","read_only":true}),
        json!({"action":"call","chain":[{"method":"control.acquire","args":[{"reason":"test"}]}]}),
    ] {
        let result = tool.call(&context, &args);
        assert!(result.is_error && result.text.contains("Computer session is closed"));
        let result = tool.call(&strict, &args);
        assert!(result.is_error && result.text.contains("Background-only"));
    }
}

#[test]
fn computer_timeout_clamps_to_bounds() {
    assert_eq!(clamp_timeout(None), Duration::from_secs(120));
    assert_eq!(clamp_timeout(Some(0.0)), Duration::from_secs(1));
    assert_eq!(clamp_timeout(Some(9999.0)), Duration::from_secs(300));
}

#[test]
fn computer_readiness_reports_a_build_without_a_desktop_backend_as_unsupported() {
    use crate::tools::surface::catalog::Readiness;
    let tool = Computer {
        session: Arc::new(ComputerSession::new(current_cwd())),
    };
    let readiness = tool.readiness(&Config::default());
    if cfg!(any(
        dial_desktop_macos,
        dial_desktop_windows,
        dial_desktop_linux
    )) {
        assert_eq!(readiness, Readiness::Unknown);
    } else {
        assert!(
            matches!(readiness, Readiness::Unsupported { .. }),
            "{readiness:?}"
        );
    }
}

#[test]
fn computer_policy_tiers() {
    assert_eq!(
        computer_policy(&json!({"action": "capabilities"})),
        Policy::Read
    );
    assert_eq!(computer_policy(&json!({"action": "close"})), Policy::Exec);
    assert_eq!(
        computer_policy(&json!({"action": "run", "code": "1"})),
        Policy::Exec
    );
    assert_eq!(
        computer_policy(&json!({"action": "run", "code": "1", "read_only": true})),
        Policy::Exec
    );
    assert_eq!(computer_policy(&Value::Null), Policy::Exec);
    assert_eq!(
        computer_policy(&json!({"action": "call", "chain": [{"method": "nope", "args": []}]})),
        Policy::Exec
    );
}

#[test]
fn computer_run_requires_exactly_one_source() {
    assert!(resolve_run_source(None, None, None).is_err());
    assert!(resolve_run_source(Some("a".into()), Some("b".into()), None).is_err());
    assert_eq!(
        resolve_run_source(Some("1".into()), None, None).unwrap(),
        "1"
    );
}

#[test]
fn computer_run_schema_explains_source_and_scope() {
    let tool = Computer {
        session: Arc::new(ComputerSession::new(current_cwd())),
    };
    let schema = tool.schema();
    let properties = &schema["function"]["parameters"]["properties"];
    let code = properties["code"]["description"].as_str().unwrap();
    assert!(
        code.contains("function body") && code.contains("desktop"),
        "{code}"
    );
    let function = properties["fn"]["description"].as_str().unwrap();
    assert!(
        function.contains("async ({ desktop })") && function.contains("code"),
        "{function}"
    );
}

#[test]
fn computer_inline_cap_keeps_head_and_tail() {
    let text: String = (0..10_000).map(|i| format!("line {i}\n")).collect();
    let capped = cap_inline(text.clone(), |_| Some("artifact://x".into()));
    assert!(capped.len() < text.len());
    assert!(capped.starts_with("line 0\n"));
    assert!(capped.contains("elided"));
    assert!(capped.contains("line 9999"));
    assert!(capped.ends_with("[raw output: artifact://x]"));
    assert_eq!(cap_inline("short".into(), |_| None), "short");
}
#[test]
fn computer_fork_close_does_not_close_parent() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = crate::tools::Workspace::new(dir.path()).unwrap();
    let config = Config::default();
    let context = ToolContext {
        workspace: &workspace,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let parent = Computer {
        session: Arc::new(ComputerSession::new(dir.path().display().to_string())),
    };
    let child = parent.fork_session().expect("computer must be owner-local");
    assert!(!child.call(&context, &json!({"action":"close"})).is_error);
    assert!(!parent.session.closed.load(Ordering::Acquire));
    assert!(
        child
            .call(&context, &json!({"action":"capabilities"}))
            .is_error
    );
    assert!(!parent.call(&context, &json!({"action":"close"})).is_error);
    // No desktop backend or process was created by any of these close-only operations.
}

fn run_ok(displays: Vec<ComputerContent>, value: Option<Value>) -> ComputerRunOk {
    ComputerRunOk {
        displays,
        return_value: value,
        ..Default::default()
    }
}

#[test]
fn computer_direct_run_shows_the_returned_value_without_changing_display_text() {
    let none = |_: &str| None;
    let out = run_tool_output(run_ok(vec![], Some(json!([{"id": "7"}]))), true, none);
    assert!(out.text.contains("\"id\": \"7\""), "{}", out.text);
    let data = out.data.unwrap();
    // The Eval helper re-displays data.text, so the fallback must not leak into it.
    assert_eq!(data["text"], "");
    assert_eq!(data["value"], json!([{"id": "7"}]));

    let shown = ComputerContent::Text {
        text: "printed".into(),
    };
    let out = run_tool_output(run_ok(vec![shown], Some(json!(5))), false, none);
    assert_eq!(out.text, "printed");
    assert_eq!(out.data.unwrap()["text"], "printed");

    let out = run_tool_output(run_ok(vec![], Some(json!("plain"))), false, none);
    assert_eq!(out.text, "plain");
    assert_eq!(run_tool_output(run_ok(vec![], None), false, none).text, "");
}

#[test]
fn computer_abort_warns_about_partial_input_only_for_actions_that_can_send_input() {
    let parse = |value: Value| parse_action(&value).unwrap();
    for (action, sends) in [
        (json!({"action": "capabilities"}), false),
        (
            json!({"action": "run", "code": "1", "read_only": true}),
            true,
        ),
        (json!({"action": "run", "code": "1"}), true),
        (
            json!({"action": "call", "chain": [{"method": "windows", "args": []}]}),
            false,
        ),
        (
            json!({"action": "call", "chain": [{"method": "click", "args": [1, 2]}]}),
            true,
        ),
    ] {
        assert_eq!(
            action_may_send_input(&parse(action.clone())),
            sends,
            "{action}"
        );
    }
    let detail = "desktop operation cancelled: the computer run was aborted; native mutation not started for this operation";
    let read = abort_message(false, detail);
    assert!(!read.contains("partial"), "{read}");
    assert!(!read.contains("Input already sent"), "{read}");
    assert!(abort_message(true, detail).contains("Input already sent may have taken effect"));
}

#[test]
fn computer_native_cancel_preserves_worker_provenance() {
    use desktop::{CancelReason, DesktopSession};
    let session = DesktopSession::new(None).unwrap();
    for (wire, expected) in [
        ("run_timeout", CancelReason::RunTimeout),
        ("run_aborted", CancelReason::RunAborted),
        ("run_failed", CancelReason::RunFailed),
        ("control_released", CancelReason::ControlReleased),
    ] {
        let token = session.token_for_test();
        rpc::dispatch(&session, "cancel", json!({"reason": wire})).unwrap();
        assert!(
            token
                .check()
                .unwrap_err()
                .message
                .contains(expected.describe())
        );
    }
}

#[test]
fn computer_real_runtime_handles_sequential_and_concurrent_reads() {
    // Real worker and native session, with no input or application/page access.
    let dir = tempfile::tempdir().unwrap();
    let session = ComputerSession::new(dir.path().display().to_string());
    let cwd = dir.path().to_str().unwrap();
    let run = || {
        let action = parse_action(&json!({"action": "run", "read_only": true,
            "code": "await wait(10); return (await desktop.control.state()).active;"}))
        .unwrap();
        let result = session
            .execute(action, cwd, false, None, None, &AbortSignal::new())
            .unwrap();
        assert_eq!(result.value["returnValue"], false, "{}", result.value);
    };
    for _ in 0..5 {
        run();
    }
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(run);
        }
    });
    run();
}

#[test]
fn computer_run_arguments_preserve_json_keys_without_changing_prototypes() {
    let dir = tempfile::tempdir().unwrap();
    let session = ComputerSession::new(dir.path().display().to_string());
    let argument = json!({
        "__proto__": {"inherited": true},
        "nested": [{"__proto__": null}],
        "text": "quote \" slash \\ newline\n😀"
    });
    let action = parse_action(&json!({
        "action": "run", "read_only": true,
        "fn": "(_, value) => ({value, own: Object.hasOwn(value, '__proto__'), ordinary: Object.getPrototypeOf(value) === Object.prototype, inherited: value.inherited === true, nestedOwn: Object.hasOwn(value.nested[0], '__proto__')})",
        "args": [argument.clone()]
    })).unwrap();
    let result = session
        .execute(
            action,
            dir.path().to_str().unwrap(),
            false,
            None,
            None,
            &AbortSignal::new(),
        )
        .unwrap();
    assert_eq!(
        result.value["returnValue"],
        json!({
            "value": argument, "own": true, "ordinary": true,
            "inherited": false, "nestedOwn": true
        })
    );
}

#[test]
fn computer_function_runs_use_async_bodies_and_keep_session_usable() {
    let dir = tempfile::tempdir().unwrap();
    let session = ComputerSession::new(dir.path().display().to_string());
    for function in [
        "(_, value) => value + 1",
        "async (_, value) => { await Promise.resolve(); return value + 1; }",
    ] {
        let action = parse_action(&json!({
            "action": "run", "read_only": true, "fn": function, "args": [41]
        }))
        .unwrap();
        let result = session
            .execute(
                action,
                dir.path().to_str().unwrap(),
                false,
                None,
                None,
                &AbortSignal::new(),
            )
            .unwrap();
        assert_eq!(result.value["returnValue"], 42);
    }
}

#[test]
fn computer_run_code_that_is_a_function_is_called_with_the_fn_scope() {
    // A local model sent function source as `code`; it now runs as `fn` would, and the run says so.
    let dir = tempfile::tempdir().unwrap();
    let session = ComputerSession::new(dir.path().display().to_string());
    let action = parse_action(&json!({
        "action": "run", "read_only": true,
        "code": "async ({ desktop }) => {\n  return 42;\n}"
    }))
    .unwrap();
    let result = session
        .execute(
            action,
            dir.path().to_str().unwrap(),
            false,
            None,
            None,
            &AbortSignal::new(),
        )
        .unwrap();
    assert_eq!(result.value["returnValue"], 42, "the function was called");
    let displays = result.value["displays"].to_string();
    assert!(displays.contains("instead of `code`"), "{displays}");
    let action = parse_action(&json!({
        "action": "run", "read_only": true, "code": "return 42;"
    }))
    .unwrap();
    let result = session
        .execute(
            action,
            dir.path().to_str().unwrap(),
            false,
            None,
            None,
            &AbortSignal::new(),
        )
        .unwrap();
    assert_eq!(result.value["returnValue"], 42, "the session stays usable");
}

#[test]
#[ignore = "requires a browser with a visible native tab strip and OS accessibility permission"]
fn browser_tabs_live_read_only() {
    let app = std::env::var("DIAL_TEST_BROWSER_APP").expect("name the intended browser");
    assert!(!app.trim().is_empty());
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let session = ComputerSession::new(cwd.to_owned());
    let action = parse_action(&json!({
        "action": "run", "read_only": true, "args": [app],
        "fn": "async ({desktop}, app) => {
            const {tabs, issues} = await desktop.browser.tabs({app});
            if (!tabs.length) throw Error(`no native tabs: ${JSON.stringify(issues)}`);
            const tab = await desktop.ref(tabs[0].ref);
            return ['radio', 'tab'].includes(tab.role) && tab.title === tabs[0].title;
        }"
    }))
    .unwrap();
    let output = session
        .execute(action, cwd, false, None, None, &AbortSignal::new())
        .unwrap();
    assert_eq!(output.value["returnValue"], true);
}

#[test]
#[ignore = "requires a visible test window and OS capture permission"]
fn listed_window_live_screenshot() {
    let app = std::env::var("DIAL_TEST_CAPTURE_APP").expect("name the intended test app");
    assert!(!app.trim().is_empty());
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let session = ComputerSession::new(cwd.to_owned());
    let action = parse_action(&json!({
        "action": "run", "read_only": true, "args": [app],
        "fn": "async ({desktop}, app) => {
            const windows = (await desktop.windows({app})).filter(w => w.app === app);
            if (windows.length !== 1) throw Error(`expected one ${app} window, found ${windows.length}`);
            return await windows[0].capture({silent: true});
        }"
    }))
    .unwrap();
    let output = session
        .execute(action, cwd, false, None, None, &AbortSignal::new())
        .unwrap();
    let shot = &output.value["returnValue"];
    let path = shot["path"].as_str().unwrap();
    let (width, height) = image::image_dimensions(path).unwrap();
    assert!(width > 0 && height > 0);
    assert_eq!(shot["width"], width);
    assert_eq!(shot["height"], height);
    println!("Window screenshot: {path}");
}

#[cfg(unix)]
mod worker {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    #[cfg(test)]
    mod window_lookup_tests;

    #[cfg(test)]
    mod control_release_tests;

    #[cfg(test)]
    mod menu_tests;
    mod verified_action_tests;

    fn window(id: &str, title: &str) -> Value {
        json!({"id": id, "app": "Brave Browser", "title": title, "pid": 1,
            "x": 0, "y": 0, "width": 10, "height": 10, "focused": false})
    }

    /// Runs `code` in the real worker over its line protocol, answering `listWindows` natives
    /// from `list_windows`; returns the run's result message.
    fn run_worker(code: &str, list_windows: impl Fn(usize) -> Value) -> Value {
        run_worker_mode(code, list_windows, true)
    }

    fn run_worker_mode(
        code: &str,
        list_windows: impl Fn(usize) -> Value,
        read_only: bool,
    ) -> Value {
        run_worker_with_natives(code, list_windows, read_only).0
    }

    fn run_worker_with_natives(
        code: &str,
        list_windows: impl Fn(usize) -> Value,
        read_only: bool,
    ) -> (Value, Vec<Value>) {
        run_worker_with_fixture(code, list_windows, read_only, |_| None)
    }

    fn run_worker_with_fixture(
        code: &str,
        list_windows: impl Fn(usize) -> Value,
        read_only: bool,
        native_override: impl Fn(&Value) -> Option<Value>,
    ) -> (Value, Vec<Value>) {
        run_worker_sequence(code, &[], list_windows, read_only, native_override)
    }

    /// Each follow-up runs in the same worker with the preceding JSON result as `previous`.
    #[test]
    fn worker_shows_unobserved_input_and_refuses_keys_for_dial_windows() {
        let windows = |pid: u32| {
            move |_| {
                let mut row = window("w1", "Chat");
                row["pid"] = json!(pid);
                row["focused"] = json!(true);
                json!([row])
            }
        };
        let methods = |natives: &[Value]| {
            natives
                .iter()
                .filter_map(|m| m["method"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        };

        // Input with no later look is captured automatically; the fixture refuses capture.
        let (result, natives) =
            run_worker_with_natives("await desktop.click(1, 1);", windows(2), false);
        assert_eq!(result["ok"], true, "{result}");
        assert!(
            methods(&natives).contains(&"capture".to_owned()),
            "{natives:?}"
        );
        assert!(
            result.to_string().contains("automatic screenshot failed"),
            "{result}"
        );

        // Non-input runs stay silent.
        let (_, natives) = run_worker_with_natives("await desktop.windows();", windows(2), false);
        assert!(
            !methods(&natives).contains(&"capture".to_owned()),
            "{natives:?}"
        );

        for code in [
            "await desktop.type('hey');",
            "await desktop.press('Enter');",
            "await (await desktop.window('w1')).type('hey');",
        ] {
            for (pid, refused) in [(7, true), (2, false)] {
                let (result, natives) = run_worker_in_dial(code, windows(pid), &[7]);
                let sent = methods(&natives)
                    .iter()
                    .any(|m| m == "typeText" || m == "keyChord");
                assert_eq!(sent, !refused, "{code} pid {pid}: {result}");
                assert_eq!(result["ok"], !refused, "{code} pid {pid}: {result}");
            }
        }
    }

    fn run_worker_in_dial(
        code: &str,
        list_windows: impl Fn(usize) -> Value,
        own_pids: &[u32],
    ) -> (Value, Vec<Value>) {
        run_worker_session(code, &[], list_windows, false, |_| None, own_pids)
    }

    fn run_worker_sequence(
        code: &str,
        follow_ups: &[(&str, &str)],
        list_windows: impl Fn(usize) -> Value,
        read_only: bool,
        native_override: impl Fn(&Value) -> Option<Value>,
    ) -> (Value, Vec<Value>) {
        run_worker_session(
            code,
            follow_ups,
            list_windows,
            read_only,
            native_override,
            &[],
        )
    }

    fn run_worker_session(
        code: &str,
        follow_ups: &[(&str, &str)],
        list_windows: impl Fn(usize) -> Value,
        read_only: bool,
        native_override: impl Fn(&Value) -> Option<Value>,
        own_pids: &[u32],
    ) -> (Value, Vec<Value>) {
        let script = supervisor::worker_script().expect("worker script");
        let mut child = Command::new("node")
            .arg(&*script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("node is required for computer worker tests");
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (lines, received) = crossbeam_channel::unbounded();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = lines.send(line);
            }
        });
        let mut send = |message: Value| writeln!(stdin, "{message}").unwrap();
        let run = |id: usize, session: &str, code: &str| {
            json!({"type": "run", "id": id.to_string(), "code": code, "timeoutMs": 20000,
            "session": {"cwd": "/", "sessionId": session, "captureMaxWidth": 100,
                "captureMaxHeight": 100, "display": "active", "readOnly": read_only, "ownPids": own_pids}})
        };
        send(run(1, "t", code));
        let mut remaining = follow_ups.iter().enumerate();
        let mut listings = 0;
        let mut control_active = true;
        let mut natives = Vec::new();
        let result = loop {
            let line = received
                .recv_timeout(Duration::from_secs(30))
                .expect("worker went silent");
            let message: Value = serde_json::from_str(&line).unwrap();
            match message["type"].as_str() {
                Some("result") => {
                    let Some((index, (session, body))) = remaining.next() else {
                        break message;
                    };
                    assert_eq!(message["ok"], true, "{message}");
                    let previous = &message["payload"]["returnValue"];
                    let next = format!("const previous = {previous};\n{body}");
                    send(run(index + 2, session, &next));
                }
                Some("native") => {
                    natives.push(message.clone());
                    let value =
                        native_override(&message).unwrap_or_else(|| {
                            match message["method"].as_str() {
                                Some("listWindows") => {
                                    listings += 1;
                                    let value = list_windows(listings);
                                    if value["isAbort"] == true
                                        || message["args"]["diagnostics"] != true
                                        || value.is_object()
                                    {
                                        value
                                    } else {
                                        json!({"windows": value, "truncated": false, "limit": null})
                                    }
                                }
                                Some("getWindow") => {
                                    let value = list_windows(0);
                                    if value.is_object() {
                                        value
                                    } else {
                                        value
                                            .as_array()
                                            .unwrap()
                                            .iter()
                                            .find(|window| window["id"] == message["args"]["id"])
                                            .cloned()
                                            .expect("fixture must contain the requested window")
                                    }
                                }
                                Some("capture") => {
                                    json!({"name": "Error", "message": "capture refused"})
                                }
                                Some("capabilities") => json!({"backend": "fake"}),
                                Some("axQuery") => json!([
                                    {"ref": "e1", "role": "textfield", "title": "Message"},
                                    {"ref": "e2", "role": "textfield", "title": "Search"}
                                ]),
                                Some("controlState") => json!({"active": control_active}),
                                Some("releaseControl") => {
                                    control_active = false;
                                    Value::Null
                                }
                                _ => Value::Null,
                            }
                        });
                    if value["isAbort"] == true || value["name"].is_string() {
                        send(
                            json!({"type": "native-result", "id": message["id"], "ok": false, "error": value}),
                        );
                    } else {
                        if matches!(
                            message["method"].as_str(),
                            Some("cancel" | "retire" | "releaseControl")
                        ) {
                            // Cleanup must be acknowledged before the worker publishes a result.
                            assert!(
                                matches!(
                                    received.recv_timeout(Duration::from_millis(30)),
                                    Err(crossbeam_channel::RecvTimeoutError::Timeout)
                                ),
                                "worker advanced before cleanup completed"
                            );
                        }
                        send(
                            json!({"type": "native-result", "id": message["id"], "ok": true, "value": value}),
                        );
                    }
                }
                _ => {}
            }
        };
        let _ = child.kill();
        let _ = child.wait();
        (result, natives)
    }

    fn brave(_: usize) -> Value {
        json!([window("12088", ""), window("12086", "ClickUpLocal")])
    }

    #[test]
    fn computer_window_and_windows_agree_and_ids_re_resolve() {
        let result = run_worker(
            "const all = await desktop.windows({ app: 'brave' });
             const byTitle = await desktop.windows({ title: 'clickup' });
             const one = await desktop.window({ title: 'clickup' });
             const text = await desktop.window('12086');
             const num = await desktop.window(12086);
             return { all: all.map(w => w.id), byTitle: byTitle.map(w => w.id), ids: [one.id, text.id, num.id] };",
            brave,
        );
        assert_eq!(result["ok"], true, "{result}");
        let value = &result["payload"]["returnValue"];
        assert_eq!(value["all"], json!(["12088", "12086"]));
        assert_eq!(value["byTitle"], json!(["12086"]));
        assert_eq!(value["ids"], json!(["12086", "12086", "12086"]));
    }

    #[test]
    fn computer_window_diagnostics_state_scope_and_distinguish_back_to_back_snapshots() {
        let result = run_worker(
            "const errors = [];
             for (const selector of [{ title: '999' }, { title: 'nothing' }]) {
               try { await desktop.window(selector); } catch (e) { errors.push(e.message); }
             }
             try { await desktop.window({ app: 'Brave' }); } catch (e) { errors.push(e.message); }
             return errors;",
            brave,
        );
        assert_eq!(result["ok"], true, "{result}");
        let errors: Vec<&str> = result["payload"]["returnValue"]
            .as_array()
            .unwrap()
            .iter()
            .map(|error| error.as_str().unwrap())
            .collect();
        assert_eq!(errors.len(), 3);
        assert!(
            errors[0].starts_with("no window matches {\"title\":\"999\"}"),
            "{}",
            errors[0]
        );
        assert!(errors[0].contains("listed 2 window(s)"));
        assert!(errors[0].contains("windows() and window(filter) share this source"));
        assert!(errors[0].contains("may be absent"));
        assert!(errors[2].starts_with("multiple windows match"));
        assert!(errors[2].contains("12088 Brave Browser"));
        let seq = |message: &str| -> u32 {
            let tail = message.split("window snapshot #").nth(1).unwrap();
            tail.split(' ').next().unwrap().parse().unwrap()
        };
        assert!(seq(errors[0]) < seq(errors[1]) && seq(errors[1]) < seq(errors[2]));
        let worker = |message: &str| {
            message
                .split("from worker ")
                .nth(1)
                .unwrap()
                .split(' ')
                .next()
                .unwrap()
                .to_owned()
        };
        assert_eq!(worker(errors[0]), worker(errors[2]));
    }

    #[test]
    fn computer_listing_cancellation_never_claims_partial_input() {
        let cancelled = |_: usize| {
            json!({"name": "ToolAbortError", "isAbort": true, "isToolError": false,
                "message": "desktop operation cancelled: run aborted; native mutation not started for this operation"})
        };
        // Catching the cancellation cannot keep the run going: the whole run
        // reports the abort, still without claiming partial input.
        let result = run_worker(
            "try { await desktop.windows(); } catch (e) { return e.message; }",
            cancelled,
        );
        assert_ne!(result["ok"], true, "{result}");
        assert_eq!(result["error"]["isAbort"], true, "{result}");
        let message = result["error"]["message"].as_str().unwrap();
        assert!(message.contains("cancelled"), "{message}");
        assert!(!message.contains("partial"), "{message}");
    }

    #[test]
    fn computer_wrong_global_gets_an_actionable_hint() {
        let result = run_worker("return await computer.windows();", brave);
        assert_eq!(result["ok"], false, "{result}");
        let message = result["error"]["message"].as_str().unwrap();
        assert!(message.starts_with("computer is not defined"), "{message}");
        assert!(message.contains("`desktop`"), "{message}");
        // Other ReferenceErrors stay untouched.
        let other = run_worker("return missing_name;", brave);
        assert_eq!(other["error"]["message"], "missing_name is not defined");
    }

    #[test]
    fn computer_element_lists_and_window_bounds_report_the_shape_without_input() {
        // A local model called element helpers on `find()`'s array and `bounds()` on a window.
        for method in ["click()", "actions()", "focus()", "bounds()"] {
            let code = format!(
                "const win = await desktop.window('12086'); const input = await win.find({{ role: 'textfield' }}); await input.{method};"
            );
            let (result, natives) = run_worker_with_natives(&code, brave, false);
            assert_eq!(result["ok"], false, "{result}");
            let error = result["error"]["message"].as_str().unwrap();
            assert!(error.contains("list of 2 element(s)"), "{error}");
            assert!(error.contains("const [el] = await win.find"), "{error}");
            assert!(
                !natives.iter().any(|call| matches!(
                    call["method"].as_str(),
                    Some("axClick" | "axFocus" | "axNode")
                )),
                "{natives:?}"
            );
        }
        let listed = run_worker(
            "const win = await desktop.window('12086'); const [el] = await win.find({ role: 'textfield' }); return { title: el.title, n: (await win.find({})).length, json: JSON.stringify(await win.find({})) };",
            brave,
        );
        assert_eq!(
            listed["payload"]["returnValue"]["title"], "Message",
            "{listed}"
        );
        assert_eq!(listed["payload"]["returnValue"]["n"], 2, "{listed}");
        assert!(
            !listed["payload"]["returnValue"]["json"]
                .as_str()
                .unwrap()
                .contains("click"),
            "{listed}"
        );
        let bounds = run_worker(
            "const win = await desktop.window('12086'); return win.bounds();",
            brave,
        );
        let error = bounds["error"]["message"].as_str().unwrap();
        assert!(error.contains("`bounds` is a property"), "{error}");
        let one = run_worker(
            "const win = await desktop.window('12086'); const el = await win.findOne({ role: 'textfield' }); return el.title;",
            brave,
        );
        assert_eq!(one["payload"]["returnValue"], "Message", "{one}");
        let result = run_worker("throw new TypeError('unrelated failure');", brave);
        assert_eq!(result["error"]["message"], "unrelated failure");
    }

    #[test]
    fn computer_function_code_is_called_with_the_fn_scope() {
        let result = run_worker(
            "async ({ desktop, wait, assert }) => [typeof desktop.windows, typeof wait, typeof assert]",
            brave,
        );
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(
            result["payload"]["returnValue"],
            json!(["function", "function", "function"]),
            "{result}"
        );
    }

    #[test]
    fn computer_handle_guesses_name_the_real_methods() {
        // Models guessed method names on window handles; the TypeError lists each handle type's methods.
        for code in [
            "const win = await desktop.window('12086'); await win.actions();",
            "const win = await desktop.window('12086'); await win.click2();",
        ] {
            let result = run_worker(code, brave);
            assert_eq!(result["ok"], false, "{result}");
            let message = result["error"]["message"].as_str().unwrap();
            assert!(message.contains("if `win` is a Dial handle"), "{message}");
            for kind in ["desktop: ", "window: ", "element: ", "display: "] {
                assert!(message.contains(kind), "{message}");
            }
            assert!(message.contains("screenshot"), "{message}");
            assert!(!message.contains("capture"), "{message}");
            assert!(message.contains("focus"), "{message}");
        }
    }

    #[test]
    fn computer_direct_run_code_sees_desktop_with_permissions_unchanged() {
        // A read_only run refuses input helpers; the context change must not relax that.
        let result = run_worker(
            "try { await desktop.click(1, 1); return 'clicked'; } catch (e) { return e.message; }",
            brave,
        );
        assert!(
            result["payload"]["returnValue"]
                .as_str()
                .unwrap()
                .contains("read-only run"),
            "{result}"
        );
    }
}

#[test]
fn locate_reads_only_this_runs_temporary_screenshots() {
    let config = Config::default();
    let signal = AbortSignal::new();
    let refuse = |path: &std::path::Path| {
        let error = locate_screenshot(
            &config,
            &json!({"path": path, "description": "the Save button"}),
            &signal,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("only screenshots"), "{path:?}: {error}");
    };
    // A subdirectory of the temporary directory is not where the worker writes screenshots.
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("dial-computer-1.png");
    std::fs::write(&outside, b"png").unwrap();
    refuse(&outside);
    let temp = std::env::temp_dir();
    let wrong_name = temp.join(format!("not-dial-{}.png", std::process::id()));
    std::fs::write(&wrong_name, b"png").unwrap();
    refuse(&wrong_name);
    std::fs::remove_file(&wrong_name).unwrap();
    #[cfg(unix)]
    {
        let link = temp.join(format!("dial-computer-link-{}.png", std::process::id()));
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        refuse(&link);
        std::fs::remove_file(&link).unwrap();
    }
    let missing_description = locate_screenshot(&config, &json!({"path": outside}), &signal);
    assert!(missing_description.is_err());
}
