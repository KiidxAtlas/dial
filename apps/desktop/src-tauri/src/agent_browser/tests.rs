use super::*;

#[test]
#[allow(clippy::unwrap_used)]
fn tool_list_is_well_formed() {
    let tools = tools();
    let tools = tools.as_array().unwrap();
    assert_eq!(tools.len(), 48);
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for name in desktop::TOOLS {
        assert!(names.contains(&name), "{name} is listed");
    }
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert!(tool["description"].as_str().unwrap().len() > 10);
    }
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), tools.len(), "tool names are unique");
    let guest = tools.iter().find(|t| t["name"] == "app_desktop").unwrap();
    assert_eq!(guest["annotations"]["readOnlyHint"], false);
    assert_eq!(
        guest["inputSchema"]["properties"]["action"]["enum"],
        json!(["state", "start", "frame", "input"])
    );
    assert_eq!(
        guest["inputSchema"]["properties"]["guestTarget"]["enum"],
        json!(["default", "linux", "windows", "macos", "vm"])
    );
    let type_tool = tools.iter().find(|t| t["name"] == "browser_type").unwrap();
    assert_eq!(type_tool["inputSchema"]["required"], json!(["text"]));
    assert!(type_tool["inputSchema"]["properties"]["ref"].is_object());
    let saved: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| n.starts_with("types_"))
        .collect();
    assert_eq!(
        saved,
        [
            "types_add_item",
            "types_create",
            "types_edit",
            "types_guide",
            "types_items",
            "types_list",
            "types_open",
            "types_remove_item",
            "types_run",
            "types_screenshot",
            "types_source",
            "types_state",
            "types_update",
            "types_update_item",
        ]
    );
    let browser_shot = tools
        .iter()
        .find(|t| t["name"] == "browser_screenshot")
        .unwrap();
    assert_eq!(browser_shot["annotations"]["readOnlyHint"], true);
    assert_eq!(
        browser_shot["inputSchema"]["properties"]["viewport"]["enum"],
        json!(["desktop", "tablet", "phone", "panel"])
    );
    let screenshot = tools
        .iter()
        .find(|t| t["name"] == "types_screenshot")
        .unwrap();
    assert_eq!(
        screenshot["annotations"]["readOnlyHint"], false,
        "capture of a private Type requires approval"
    );
    assert_eq!(screenshot["inputSchema"]["required"], json!(["type"]));
    for name in ["types_run", "types_open", "types_edit", "types_state"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(
            tool["annotations"]["readOnlyHint"], false,
            "{name} acts on the user's Type"
        );
    }
}

#[test]
fn targets_are_read_from_ref_selector_or_name() {
    assert_eq!(target(&json!({"ref": 3})).unwrap(), Some(json!({"ref": 3})));
    assert_eq!(
        target(&json!({"ref": "[7]"})).unwrap(),
        Some(json!({"ref": 7}))
    );
    assert_eq!(
        target(&json!({"selector": " #go "})).unwrap(),
        Some(json!({"selector": "#go"}))
    );
    assert_eq!(
        target(&json!({"name": "Sign in", "selector": ""})).unwrap(),
        Some(json!({"name": "Sign in"}))
    );
    assert_eq!(target(&json!({})).unwrap(), None);
    assert!(target(&json!({"ref": 0})).is_err());
    assert!(target(&json!({"ref": "x"})).is_err());
    assert!(required_target(&json!({})).is_err());
}

#[test]
fn arguments_are_embedded_as_json_literals() {
    let script = fill(
        TYPE,
        &[
            ("QUERY", json!({"name": "a\"b"})),
            ("TEXT", json!("</script>\n'\"")),
            ("CLEAR", json!(true)),
            ("SUBMIT", json!(false)),
        ],
    );
    assert!(script.contains(r#"A.find({"name":"a\"b"})"#));
    assert!(script.contains(r#"const text = "</script>\n'\"";"#));
    assert!(!script.contains("QUERY") && !script.contains("CLEAR") && !script.contains("SUBMIT"));
    let full = action(&script);
    assert!(full.starts_with(HELPERS));
    assert!(full.ends_with("});"));
}

#[test]
fn fill_does_not_corrupt_values_containing_other_placeholder_names() {
    let script = fill(
        TYPE,
        &[
            ("QUERY", json!({"name": "TEXT CLEAR SUBMIT"})),
            ("TEXT", json!("CLEAR and SUBMIT and QUERY")),
            ("CLEAR", json!(true)),
            ("SUBMIT", json!(false)),
        ],
    );
    assert!(
        script.contains(r#"A.find({"name":"TEXT CLEAR SUBMIT"})"#),
        "QUERY was corrupted: {script}"
    );
    assert!(
        script.contains(r#"const text = "CLEAR and SUBMIT and QUERY";"#),
        "TEXT was corrupted: {script}"
    );
    assert!(script.contains("if (true) document.execCommand('selectAll');"));
    assert!(script.contains("(true ? '' : el.value)"));
    assert!(script.contains("return false ?"));
    assert!(EVAL.contains("setTimeout(() => { delete A.done[id]; }"));
}

#[test]
fn outcomes_are_unwrapped() {
    assert_eq!(parse_outcome(r#"{"ok":true,"value":3}"#).unwrap(), json!(3));
    let wrapped = serde_json::to_string(r#"{"ok":true,"value":"done"}"#).unwrap();
    assert_eq!(parse_outcome(&wrapped).unwrap(), json!("done"));
    assert_eq!(parse_outcome(r#"{"ok":true}"#).unwrap(), Value::Null);
    assert_eq!(
        parse_outcome(r#"{"ok":false,"error":"No element [9]"}"#).unwrap_err(),
        "No element [9]"
    );
    assert!(parse_outcome("null").is_err());
    assert!(parse_outcome("not json").is_err());
    assert!(parse_outcome("").unwrap_err().contains("syntax"));
}

// Run with: cargo test --lib click_respects_webkit_actionability -- --ignored
#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires Swift and a local macOS WebKit session; uses an isolated, windowless page"]
fn click_respects_webkit_actionability() {
    use std::process::Stdio;

    let button = r#"<button id="target">Run action</button>"#;
    let cover = r#"<div aria-label="Overlay" style="position:fixed;inset:0"></div>"#;
    let cases = [
        ("disabled and covered", format!(r#"<button id="target" disabled>Run action</button>{cover}"#), json!({"selector":"#target"}), Some("disabled"), json!([])),
        ("disabled with a hit-testable child", r#"<button id="target" disabled><span>Run action</span></button>"#.into(), json!({"ref":1}), Some("disabled"), json!([])),
        ("selector targets a child of a disabled button", r#"<button id="target" disabled><span>Run action</span></button>"#.into(), json!({"selector":"#target span"}), Some("disabled"), json!([])),
        ("disabled by fieldset", format!("<fieldset disabled>{button}</fieldset>"), json!({"name":"Run action"}), Some("disabled"), json!([])),
        ("covered but enabled", format!("{button}{cover}"), json!({"selector":"#target"}), Some("Overlay"), json!([])),
        ("hidden", format!("<div hidden>{button}</div>"), json!({"selector":"#target"}), Some("visible"), json!([])),
        ("ignores pointer input", format!(r#"<div style="pointer-events:none">{button}</div>"#), json!({"selector":"#target"}), Some("hit"), json!([])),
        ("disabled by a pointerdown handler", r#"<button id="target" onpointerdown="this.disabled = true">Run action</button>"#.into(), json!({"selector":"#target"}), Some("changed during pointer events"), json!(["pointerdown:BUTTON"])),
        ("enabled button with a hit-testable child", r#"<button id="target"><span>Run action</span></button>"#.into(), json!({"ref":1}), None, json!(["pointerdown:SPAN", "click:SPAN"])),
        ("SVG hit inside a button", r#"<button id="target" aria-label="Graphic button"><svg width="30" height="30"><rect width="30" height="30"/></svg></button>"#.into(), json!({"name":"Graphic button"}), None, json!(["pointerdown:rect", "click:rect"])),
        ("selector targets an SVG shape directly", r#"<svg width="30" height="30"><rect id="target" tabindex="0" width="30" height="30"/></svg>"#.into(), json!({"selector":"#target"}), None, json!(["pointerdown:rect", "click:rect"])),
        ("scroll to an off-screen checkbox", r#"<style>html { scroll-behavior: smooth }</style><div style="height:2000px"></div><input id="target" aria-label="Check item" type="checkbox">"#.into(), json!({"name":"Check item"}), None, json!(["pointerdown:INPUT", "click:INPUT"])),
    ];
    let snapshot = action(&SNAPSHOT.replace("LIMIT", &SNAPSHOT_LIMIT.to_string()));
    let mut script = String::from("(() => { const results = [];");
    for (_, html, args, _, _) in &cases {
        let script_click = action(&fill(CLICK, &[("QUERY", required_target(args).unwrap())]));
        script.push_str(&format!(
            r#"document.body.innerHTML = {};
            window.scrollTo(0, 0);
            eval({});
            {{
                const target = document.querySelector('#target');
                const events = [];
                for (const type of ['pointerdown', 'click']) {{
                    document.body.addEventListener(type, e => events.push(type + ':' + e.target.tagName), {{once: true}});
                }}
                const outcome = eval({});
                results.push({{ outcome, events, focused: document.activeElement === target, checked: !!target.checked }});
                // Discard observers too, so a rejected click cannot leak into another case.
                document.body.replaceWith(document.createElement('body'));
            }}"#,
            json!(html), json!(snapshot), json!(script_click),
        ));
    }
    script.push_str("return JSON.stringify(results); })()");

    let mut child = Command::new("swift")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/agent_browser/click_fixture.swift"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the disposable WebKit fixture");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let results: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(results.len(), cases.len());
    for ((name, _, _, reason, events), result) in cases.into_iter().zip(results) {
        let outcome = parse_outcome(result["outcome"].as_str().unwrap());
        if let Some(reason) = reason {
            assert!(
                matches!(&outcome, Err(error) if error.contains(reason)),
                "{name}: {outcome:?}"
            );
        } else {
            assert!(outcome.is_ok(), "{name}: {outcome:?}");
        }
        assert_eq!(result["events"], events, "{name}");
        assert_eq!(result["focused"], json!(reason.is_none()), "{name}");
        assert_eq!(
            result["checked"],
            json!(name == "scroll to an off-screen checkbox"),
            "{name}"
        );
    }
}

#[test]
fn snapshots_read_as_text() {
    let text = format_snapshot(&json!({
        "url": "http://localhost:5173/",
        "title": "",
        "scrollY": 0,
        "height": 2000,
        "viewport": 800,
        "headings": ["h1 Welcome"],
        "elements": ["[1] link \"Docs\" -> /docs", "[2] textbox \"Search\""],
        "total": 2
    }));
    assert!(text.starts_with("Page: (untitled)\nURL: http://localhost:5173/\n"));
    assert!(text.contains("Headings:\n  h1 Welcome\n"));
    assert!(text.contains("Elements (2 of 2 visible):\n[1] link \"Docs\" -> /docs\n[2] textbox"));
    let empty = format_snapshot(&json!({"url": "about:blank", "title": "X"}));
    assert!(empty.contains("No visible interactive elements."));
}

#[test]
fn requests_need_the_token() {
    let line = |token: &str, tool: &str| {
        serde_json::to_string(&Request {
            token: token.into(),
            workspace: "a".into(),
            tool: tool.into(),
            arguments: json!({}),
        })
        .unwrap()
    };
    let mut ran = false;
    let denied = handle(
        &line("wrong", "browser_read"),
        "secret",
        |_| true,
        |_| {
            ran = true;
            Ok(Reply::text("x"))
        },
    );
    assert_eq!(denied, Reply::error("Not authorized"));
    assert!(!ran);
    assert_eq!(
        handle("{", "secret", |_| true, |_| unreachable!()),
        Reply::error("Bad request")
    );
    assert_eq!(
        handle(
            &line("secret", PING),
            "secret",
            |_| true,
            |_| unreachable!()
        ),
        Reply::text("pong")
    );
    assert!(
        !handle(
            &line("secret", "browser_click"),
            "secret",
            |root| root == "b",
            |_| unreachable!()
        )
        .ok
    );
    let failed = handle(
        &line("secret", "browser_read"),
        "secret",
        |_| true,
        |request| Err(format!("{} failed", request.tool)),
    );
    assert_eq!(failed, Reply::error("browser_read failed"));
}

#[test]
fn tokens_are_long_and_fresh() {
    let (a, b) = (new_token(), new_token());
    assert_eq!(a.len(), 64);
    assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, b);
    assert!(same(&a, &a.clone()) && !same(&a, &b) && !same(&a, "short"));
}

#[test]
fn the_endpoint_file_round_trips_privately() {
    let dir = std::env::temp_dir().join(format!("dial-agent-browser-{}", std::process::id()));
    let file = dir.join("sub/endpoint.json");
    let endpoint = Endpoint {
        port: 4321,
        token: "t".into(),
        pid: std::process::id(),
    };
    write_endpoint(&file, &endpoint).unwrap();
    assert_eq!(read_endpoint(&file), Some(endpoint.clone()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // Another process's file stays.
    write_endpoint(&file, &Endpoint { pid: 1, ..endpoint }).unwrap();
    remove_endpoint(&file);
    assert!(file.exists());
    write_endpoint(
        &file,
        &Endpoint {
            pid: std::process::id(),
            port: 1,
            token: "t".into(),
        },
    )
    .unwrap();
    remove_endpoint(&file);
    assert!(!file.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_mcp_entry_runs_this_binary_as_the_bridge() {
    let exe = Path::new("/Applications/Dial \"Desktop\".app/x\\y");
    let entry = mcp_entry(exe);
    assert!(entry.contains(r#"program = "/Applications/Dial \"Desktop\".app/x\\y""#));
    assert!(entry.contains(r#"args = ["--browser-mcp"]"#));
    assert!(entry.contains("trust_read_only_hint = true"));

    let path = Path::new("/bin/dial-desktop");
    let current =
        json!({"program": "/bin/dial-desktop", "args": ["--browser-mcp"], "enabled": true});
    assert!(needs_registration(None, path));
    assert!(!needs_registration(Some(&current), path));
    assert!(needs_registration(
        Some(&current),
        Path::new("/new/dial-desktop")
    ));
    assert!(needs_registration(Some(&json!({"url": "http://x"})), path));
    let off = json!({"program": "/old", "enabled": false});
    assert!(
        !needs_registration(Some(&off), path),
        "the user's choice to turn it off stays"
    );
}

#[test]
fn disposable_desktop_builds_do_not_contact_the_global_config() {
    let dir = tempfile::tempdir().unwrap();
    let missing_engine = dir.path().join("missing-engine");
    let disposable = dir
        .path()
        .join(".tmp/cargo-target/session-a/debug/dial-desktop");
    assert!(!register(&missing_engine, &disposable).unwrap());

    for stable in [
        "Applications/Dial.app/Contents/MacOS/dial-desktop",
        "target/debug/dial-desktop",
        "workspace/cargo-target/debug/dial-desktop",
    ] {
        assert!(register(&missing_engine, &dir.path().join(stable)).is_err());
    }
}

#[test]
fn calls_are_described_for_the_user() {
    assert_eq!(
        describe_call("browser_open", &json!({"url": "localhost:3000"})),
        "Opening localhost:3000"
    );
    assert_eq!(
        describe_call("browser_click", &json!({"ref": 4})),
        "Clicking [4]"
    );
    assert_eq!(
        describe_call("browser_type", &json!({"name": "Email"})),
        "Typing into \"Email\""
    );
}

fn setting(key: &str, source: Option<&str>, redacted: bool) -> crate::settings::SettingView {
    crate::settings::SettingView {
        key: key.into(),
        label: format!("Label of {key}"),
        description: String::new(),
        tab: "Common".into(),
        section: "General".into(),
        control: crate::settings::Control::Toggle,
        value: json!(true),
        default: json!(false),
        modified: true,
        redacted,
        restart: false,
        source: source.map(Into::into),
        member_sources: Default::default(),
        leaf_sources: Default::default(),
    }
}

#[test]
fn desktop_settings_that_govern_the_agent_are_the_users() {
    for key in [
        "approval",
        "sandbox.mode",
        "sandbox",
        "shell.git_guard",
        "mcp",
        "keys",
        "browser.allow_install",
        "memory.hindsight.api_key_env",
        "integrations.github_token",
        "replay.enabled",
        "replay.audio",
        "replay.microphone",
        // A table that holds a protected key.
        "browser",
        "image",
        "replay",
        " Approval ",
        "",
    ] {
        assert!(desktop::protected(key), "{key:?} is protected");
    }
    for key in [
        "ui.autocomplete_items",
        "compaction.max_tokens",
        "memory.autolearn",
        "browser.auto_localhost",
        "sandboxed",
        "approvals_ui",
        "replay.seconds",
    ] {
        assert!(!desktop::protected(key), "{key:?} is open to the agent");
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn desktop_set_setting_checks_the_row_and_picks_a_scope() {
    let rows = [
        setting("memory.autolearn", None, false),
        setting("ui.theme", Some("global"), false),
        setting("voice.secret_thing", None, true),
        setting("sandbox.mode", None, false),
        setting("replay.microphone", None, false),
    ];
    let plan = |key: &str, args: Value, reset: bool| desktop::plan_change(&rows, key, &args, reset);
    assert_eq!(
        plan("memory.autolearn", json!({"value": false}), false).unwrap(),
        ("project", Some(json!(false)))
    );
    assert_eq!(
        plan("ui.theme", json!({"value": "x"}), false).unwrap(),
        ("global", Some(json!("x")))
    );
    assert_eq!(
        plan("ui.theme", json!({"scope": "project"}), true).unwrap(),
        ("project", None)
    );
    assert!(
        plan("memory.autolearn", json!({}), false)
            .unwrap_err()
            .contains("value")
    );
    assert!(
        plan(
            "memory.autolearn",
            json!({"value": 1, "scope": "everywhere"}),
            false
        )
        .is_err()
    );
    assert!(
        plan("nope", json!({"value": 1}), false)
            .unwrap_err()
            .contains("No setting")
    );
    assert!(
        plan("voice.secret_thing", json!({"value": 1}), false)
            .unwrap_err()
            .contains("credential")
    );
    assert!(
        plan("sandbox.mode", json!({"value": "off"}), false)
            .unwrap_err()
            .contains("only the user")
    );
    for (args, reset) in [(json!({"value": true}), false), (json!({}), true)] {
        assert!(
            plan("replay.microphone", args, reset)
                .unwrap_err()
                .contains("only the user")
        );
    }
}

#[test]
fn desktop_settings_list_filters_and_hides_credentials() {
    let rows = [
        setting("memory.autolearn", None, false),
        setting("voice.secret_thing", Some("project"), true),
        setting("sandbox.mode", None, false),
    ];
    let all = desktop::list_settings(&rows, &json!({}));
    assert!(all.contains("memory.autolearn = true (default false)"));
    assert!(all.contains("voice.secret_thing = (hidden)"));
    assert!(all.contains("saved in project"));
    assert!(
        all.lines()
            .find(|l| l.starts_with("sandbox.mode"))
            .is_some_and(|l| l.ends_with("user only"))
    );
    let some = desktop::list_settings(&rows, &json!({"query": "autolearn"}));
    assert_eq!(some.lines().count(), 1);
    assert!(
        desktop::list_settings(&rows, &json!({"tab": "nowhere"}))
            .starts_with("No setting matches. Tabs: Common")
    );
}

#[test]
fn screenshot_viewport_defaults_to_desktop_and_validates_overrides() {
    for (args, expected) in [
        (json!({}), ScreenshotViewport::Desktop),
        (json!({"viewport": "desktop"}), ScreenshotViewport::Desktop),
        (json!({"viewport": "tablet"}), ScreenshotViewport::Tablet),
        (json!({"viewport": "phone"}), ScreenshotViewport::Phone),
        (json!({"viewport": "panel"}), ScreenshotViewport::Panel),
        (
            json!({"width": 1440, "height": 900}),
            ScreenshotViewport::Custom {
                width: 1440,
                height: 900,
            },
        ),
    ] {
        assert_eq!(
            parse_screenshot_viewport(&args).unwrap(),
            expected,
            "{args}"
        );
    }
    assert_eq!(ScreenshotViewport::Desktop.size(), Some((1280.0, 800.0)));
    assert_eq!(ScreenshotViewport::Tablet.size(), Some((820.0, 1180.0)));
    assert_eq!(ScreenshotViewport::Phone.size(), Some((390.0, 844.0)));
    assert_eq!(ScreenshotViewport::Panel.size(), None);
    assert_eq!(
        ScreenshotViewport::Custom {
            width: 1440,
            height: 900
        }
        .size(),
        Some((1440.0, 900.0))
    );
    for invalid in [
        json!({"viewport": "widescreen"}),
        json!({"viewport": 123}),
        json!({"width": 1280}),
        json!({"height": 800}),
        json!({"width": 100, "height": 800}),
        json!({"width": 1280, "height": 100}),
        json!({"width": 4000, "height": 800}),
        json!({"viewport": "desktop", "width": 1280, "height": 800}),
    ] {
        assert!(parse_screenshot_viewport(&invalid).is_err(), "{invalid}");
    }
}
