use super::*;

#[cfg(unix)]
#[test]
fn provider_setup_worker_selects_its_authority_before_auth_and_never_retries_it() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let wait = Duration::from_secs(5);
    for mode in [
        "modern",
        "workspace",
        "legacy",
        "ambiguous",
        "failed_auth",
        "close_pending",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join(mode);
        let root = dir.path().to_path_buf();
        fs::write(&script, r#"#!/bin/sh
mode=${0##*/}
if [ "$*" = 'rpc --provider-admin --help' ]; then
    case "$mode" in
        modern|failed_auth|close_pending) printf 'Usage: dial rpc [OPTIONS]\n\n  --provider-admin\n'; exit 0 ;;
        workspace) printf 'Usage: dial.exe rpc [OPTIONS]\r\n\r\n  --provider-admin\r\n'; exit 0 ;;
        legacy) printf "error: unexpected argument '--provider-admin' found\r\n\r\nUsage: dial.exe rpc [OPTIONS]\r\n" >&2; exit 2 ;;
        ambiguous) printf 'Usage: dial rpc [OPTIONS]\n'; exit 0 ;;
    esac
fi
printf '%s\n' "$*" >> "$0.log"
printf '%s\n' '{"event":"ready","supported_protocol_versions":[2],"methods":["hello","login","auth_cancel","shutdown"]}'
while IFS= read -r line; do
    printf '%s\n' "$line" >> "$0.log"
    id=$(printf '%s\n' "$line" | sed -nE 's/.*"id":([0-9]+).*/\1/p')
    case "$line" in
        *'"method":"hello"'*) result='{"protocol_version":2}' ;;
        *'"method":"login"'*)
            if [ "$mode" = failed_auth ]; then
                printf '{"id":%s,"error":{"code":"failed","message":"auth refused"}}\n' "$id"
            else
                login=$id
                printf '%s\n' '{"event":"auth_prompt","provider":"api-key:fixture","prompt_id":"p1","secret":true}'
            fi
            continue ;;
        *'"method":"auth_cancel"'*)
            printf '{"id":%s,"error":{"code":"failed","message":"sign-in cancelled"}}\n' "$login"
            result='{"cancelling":true}' ;;
        *'"method":"shutdown"'*) printf '{"id":%s,"result":{"closing":true}}\n' "$id"; exit 0 ;;
        *) exit 1 ;;
    esac
    printf '{"id":%s,"result":%s}\n' "$id" "$result"
done
"#).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let log = script.with_extension("log");
        let launch = match mode {
            "legacy" => "rpc --legacy".to_owned(),
            "workspace" => format!("rpc --provider-admin --dir {}", root.display()),
            _ => "rpc --provider-admin".to_owned(),
        };
        let mut engine = Engine::spawn_checked(
            move || {
                provider_setup::prepare(&script, &root, mode == "workspace", || {
                    Ok(Launch::new(&script).arg("--legacy"))
                })
            },
            Arc::new(|| {}),
            None,
            false,
        );
        let connection = engine.updates.recv_timeout(wait).unwrap();
        if mode == "ambiguous" {
            let failure = provider_setup::panel_event(connection).unwrap();
            assert_eq!(failure["event"], "failed");
            assert!(!log.exists());
            continue;
        }
        assert!(matches!(connection, Update::Connected(_)), "{connection:?}");
        let params = json!({"provider":"api-key:fixture"});
        let login = engine.rpc("login", params.clone()).unwrap();
        if mode != "failed_auth" {
            let event = engine.updates.recv_timeout(wait).unwrap();
            let event = provider_setup::panel_event(event).unwrap();
            assert_eq!(event["event"], "auth_prompt");
            assert_eq!(event["secret"], true);
            if mode != "close_pending" {
                let reply = engine
                    .rpc("auth_cancel", params)
                    .unwrap()
                    .recv_timeout(wait)
                    .unwrap()
                    .unwrap();
                assert_eq!(reply["cancelling"], true);
            }
        }
        if mode != "close_pending" {
            let error = login.recv_timeout(wait).unwrap().unwrap_err();
            assert_eq!(
                error.to_string(),
                if mode == "failed_auth" {
                    "auth refused"
                } else {
                    "sign-in cancelled"
                }
            );
        }
        engine.request_stop();
        engine.shutdown();
        if mode == "close_pending" {
            assert_eq!(
                login.recv_timeout(wait),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
        }
        let log = fs::read_to_string(log).unwrap();
        assert_eq!(
            log.lines()
                .filter(|line| line.starts_with("rpc "))
                .collect::<Vec<_>>(),
            [launch]
        );
        assert_eq!(log.matches("\"method\":\"login\"").count(), 1);
        assert!(log.contains("\"method\":\"shutdown\""));
    }
}

#[test]
fn settings_replies_only_schedule_apply_for_confirmed_changes() {
    assert_eq!(
        settings_change("set_setting", &json!({"saved": true})),
        Ok(true)
    );
    assert_eq!(
        settings_change("set_settings", &json!({"saved": true})),
        Ok(true)
    );
    assert_eq!(
        settings_change("reset_setting", &json!({"removed": true})),
        Ok(true)
    );
    assert_eq!(
        settings_change("reset_setting", &json!({"removed": false})),
        Ok(false)
    );
    assert_eq!(
        settings_change("reset_setting", &json!({"removed": "false"})),
        Err(unconfirmed_settings_write())
    );
    assert_eq!(
        settings_change("set_setting", &Value::Null),
        Err(unconfirmed_settings_write())
    );
}

#[cfg(unix)]
#[test]
fn saved_settings_receipts_follow_the_exact_wire_reply() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("dial");
    fs::write(&script, r##"#!/bin/sh
printf '%s\n' '{"event":"ready","session_id":"s1","model":"fixture","supported_protocol_versions":[1],"methods":["get_settings","shutdown"]}'
IFS= read -r first && IFS= read -r second || exit 1
printf '%s\n' '{"id":2,"result":{"settings":[]}}' '{"id":1,"result":{"settings":[{"key":"missing_value"}]}}'
IFS= read -r third || exit 1
printf '%s\n' '{"id":3,"error":{"code":"busy","message":"Settings unavailable"}}'
IFS= read -r shutdown
printf '%s\n' '{"id":4,"result":{}}'
"##).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let mut engine = Engine::spawn(Launch::new(&script), Arc::new(|| {}));
    let wait = Duration::from_secs(5);
    let older = engine.submit(Command::GetSettings).unwrap();
    let newer = engine.submit(Command::GetSettings).unwrap();
    assert_eq!(newer.recv_timeout(wait).unwrap(), Ok(json!(2)));
    assert_eq!(
        older.recv_timeout(wait).unwrap(),
        Err("Dial did not return saved settings".into())
    );
    let refused = engine
        .submit(Command::GetSettings)
        .unwrap()
        .recv_timeout(wait)
        .unwrap();
    assert_eq!(
        refused,
        Err(RpcFailure::Coded {
            code: "busy".into(),
            message: "Settings unavailable".into()
        })
    );
    engine.shutdown();
}

#[cfg(unix)]
#[test]
fn fork_before_uses_the_active_wire_and_only_a_negotiated_private_legacy_fallback() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let wait = Duration::from_secs(5);
    for (mode, launches, private) in [
        ("modern", 1, true),
        ("refused", 1, true),
        ("lost", 1, true),
        ("shared", 1, true),
        ("unknown", 1, true),
        ("unverified", 1, false),
        ("legacy", 2, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("dial");
        let log = dir.path().join("requests");
        fs::write(&script, r##"#!/bin/sh
printf 'launch\n' >> "$LOG"
methods='"state","fork_session","branch_session","messages_page","shutdown"'
case "$MODE" in
    modern|refused|lost) methods="$methods,\"fork_before\"" ;;
    unknown) methods='"shutdown"' ;;
esac
features='{}'
if [ "$MODE" = shared ]; then features='{"shared_service":true}'; fi
printf '{"event":"ready","session_id":"source","model":"fixture","supported_protocol_versions":[1],"methods":[%s],"features":%s}\n' "$methods" "$features"
while IFS= read -r line; do
    printf '%s\n' "$line" >> "$LOG"
    id=$(printf '%s\n' "$line" | sed -nE 's/.*"id":([0-9]+).*/\1/p')
    case "$line" in
        *'"method":"state"'*) result='{"workspace":{"root":"/test"},"session_id":"source","busy":false}' ;;
        *'"method":"fork_before"'*)
            if [ "$MODE" = lost ]; then exit 0; fi
            if [ "$MODE" = refused ]; then
                printf '{"id":%s,"error":{"code":"unknown_method","message":"fork unavailable"}}\n' "$id"
                continue
            fi
            result='{"session_id":"copy","forked_from":"source"}' ;;
        *'"method":"fork_session"'*) result='{"session_id":"copy"}' ;;
        *'"method":"messages_page"'*) result='{"messages":[{"role":"user","content":"continue"},{"role":"user","content":"continue"}],"next_offset":null}' ;;
        *'"method":"branch_session"'*) result='{}' ;;
        *'"method":"shutdown"'*) printf '{"id":%s,"result":{}}\n' "$id"; exit 0 ;;
        *) exit 1 ;;
    esac
    printf '{"id":%s,"result":%s}\n' "$id" "$result"
done
"##).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let launch = Launch::new(&script).env("MODE", mode).env("LOG", &log);
        let mut engine = Engine::spawn_with(move || launch, Arc::new(|| {}), None, private);
        let reply = engine
            .fork_before(ForkBefore {
                workspace_root: "/test".into(),
                session_id: "source".into(),
                prompt: "continue".into(),
                occurrence: 2,
                matches: 2,
            })
            .unwrap()
            .recv_timeout(wait);
        if matches!(mode, "modern" | "legacy") {
            assert_eq!(
                ForkBefore::copied_session("source", &reply.unwrap().unwrap()).unwrap(),
                "copy",
                "{mode}"
            );
        } else if mode == "lost" {
            assert!(
                matches!(reply, Err(mpsc::RecvTimeoutError::Disconnected)),
                "{mode}: {reply:?}"
            );
        } else {
            assert!(reply.unwrap().is_err(), "{mode}");
        }
        engine.shutdown();
        let wire = fs::read_to_string(log).unwrap();
        assert_eq!(
            wire.lines().filter(|line| *line == "launch").count(),
            launches,
            "{mode}"
        );
        let requests: Vec<Value> = wire
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let fork = requests.iter().find(|frame| frame["method"] == FORK_BEFORE);
        if matches!(mode, "modern" | "refused" | "lost") {
            assert_eq!(
                fork.unwrap()["params"],
                json!({"workspace_root":"/test","session_id":"source","prompt":"continue","occurrence":2,"matches":2})
            );
        } else {
            assert!(fork.is_none(), "{mode}");
        }
        let legacy: Vec<&str> = requests
            .iter()
            .filter_map(|frame| frame["method"].as_str())
            .filter(|method| matches!(*method, "fork_session" | "messages_page" | "branch_session"))
            .collect();
        assert_eq!(
            legacy,
            if mode == "legacy" {
                vec!["fork_session", "messages_page", "branch_session"]
            } else {
                vec![]
            },
            "{mode}"
        );
    }
}

#[test]
fn commands_map_to_documented_wire_requests() {
    let (purpose, method, params) = Command::Send {
        type_context: None,
        client_context: None,
        identity_context: None,
        text: "hi".into(),
        images: vec![],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
    }
    .request();
    assert_eq!((purpose, method), (Purpose::Turn, "send"));
    assert_eq!(
        params,
        json!({"text": "hi"}),
        "a plain prompt names no attachments"
    );

    let (_, _, params) = Command::Send {
        type_context: None,
        client_context: None,
        identity_context: None,
        text: "  \n".into(),
        images: vec!["/tmp/a.png".into()],
        live: None,
        inline_images: vec!["iVBORw==".into()],
        media: Vec::new(),
    }
    .request();
    let prompt = params["text"].as_str().unwrap();
    for instruction in [
        "infer my intent",
        "take the relevant action",
        "ask a focused question",
    ] {
        assert!(
            prompt.contains(instruction),
            "missing instruction: {instruction}"
        );
    }
    assert_eq!(params["images"], json!(["/tmp/a.png"]));
    assert_eq!(params["inline_images"], json!(["iVBORw=="]));

    let (_, _, params) = Command::Send {
        type_context: None,
        client_context: None,
        identity_context: None,
        text: "Only describe the layout.".into(),
        images: vec!["/tmp/a.png".into()],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
    }
    .request();
    assert_eq!(params["text"], "Only describe the layout.");

    let (purpose, method, params) = Command::Approve {
        approval_id: "a1".into(),
        decision: Decision::Always,
    }
    .request();
    assert_eq!((purpose, method), (Purpose::Approve, "approve"));
    assert_eq!(params, json!({"approval_id": "a1", "decision": "always"}));

    let (_, method, params) = Command::Resume("s9".into()).request();
    assert_eq!(method, "resume");
    assert_eq!(params, json!({"session_id": "s9"}));

    let (purpose, method, params) = Command::DeleteSession("s4".into()).request();
    assert_eq!(
        (purpose, method),
        (Purpose::DeleteSession, "delete_session")
    );
    assert_eq!(params, json!({"session_id": "s4"}));

    assert_eq!(Command::ListSessions.request().1, "list_sessions");
    assert_eq!(Command::ListSessions.request().2["include_empty"], true);
    let fresh = Command::NewSession(NewSessionSetup {
        keep_from: Some("s1".into()),
        keep_folders: true,
        plan_mode: true,
        approval: Some("auto".into()),
    });
    let offered = OptionalFields {
        new_session_setup: true,
        ..Default::default()
    };
    for (command, supported, params) in [
        (
            &fresh,
            offered,
            json!({"keep_from":"s1","keep_folders":true,"plan_mode":true,"approval":"auto"}),
        ),
        // An older engine refuses unknown params, so it starts a plain session instead.
        (&fresh, OptionalFields::default(), json!({})),
        (&Command::NewSession(Default::default()), offered, json!({})),
    ] {
        let (_, method, sent) = command.negotiated_request(supported);
        assert_eq!((method, sent), ("new_session", params));
    }
    assert_eq!(Command::Abort.request().1, "abort");
    assert_eq!(Command::Recover.request().1, "recovery_snapshot");

    let (purpose, method, params) = Command::Steer {
        text: "use the v2 API".into(),
        scope: None,
    }
    .request();
    assert_eq!((purpose, method), (Purpose::Steer, "steer"));
    assert_eq!(params, json!({"text": "use the v2 API"}));
    // A retry is a turn, settled by its own reply.
    assert_eq!(
        Command::Retry {
            client_context: None,
            identity_context: None
        }
        .request(),
        (Purpose::Turn, "retry", json!({}))
    );
    assert_eq!(
        Command::Compact {
            method: None,
            instructions: None
        }
        .request(),
        (Purpose::Compact, "compact", json!({"reason": "manual"}))
    );
    assert_eq!(
        Command::Compact {
            method: Some("handoff".into()),
            instructions: Some("Keep decisions".into())
        }
        .request(),
        (
            Purpose::Compact,
            "compact",
            json!({"reason": "manual", "method": "handoff", "require_method": true, "instructions": "Keep decisions"})
        )
    );

    // The file name picks the export format; the path goes through unchanged.
    for (path, format) in [
        ("notes/s1.md", "markdown"),
        ("s1.html", "html"),
        ("out/S1.HTM", "html"),
        ("s1", "markdown"),
    ] {
        let (purpose, method, params) = Command::Export {
            session_id: "s1".into(),
            path: path.into(),
        }
        .request();
        assert_eq!((purpose, method), (Purpose::Export, "export"));
        assert_eq!(
            params,
            json!({"format": format, "path": path, "session_id":"s1"})
        );
    }
}

#[test]
fn question_commands_carry_the_correlation() {
    let question =
        QuestionRef::of(&json!({"question_id": "q1", "generation": 3, "session_id": "s1"}))
            .unwrap();
    let correlation = json!({"question_id": "q1", "generation": 3, "session_id": "s1"});
    let (purpose, method, params) = Command::QuestionPresented(question.clone()).request();
    assert_eq!(
        (purpose, method),
        (Purpose::QuestionPresented, "question_presented")
    );
    assert_eq!(params, correlation);

    let result = json!({"id": "a", "selectedOptions": ["origin"]});
    let (purpose, method, params) = Command::AnswerQuestion {
        question: question.clone(),
        kind: "answers".into(),
        results: vec![result.clone()],
    }
    .request();
    assert_eq!((purpose, method), (Purpose::Answer, "question_answer"));
    assert_eq!(
        params,
        json!({"question_id": "q1", "generation": 3, "session_id": "s1", "kind": "answers", "results": [result]})
    );
    // The engine rejects results on cancel, so none are sent.
    let (_, _, params) = Command::AnswerQuestion {
        question,
        kind: "cancel".into(),
        results: vec![],
    }
    .request();
    assert_eq!(params.get("results"), None);

    assert_eq!(
        QuestionRef::of(&json!({"question_id": "q1", "session_id": "s1"})),
        None
    );
}

#[test]
fn every_decision_has_its_wire_name() {
    let names: Vec<_> = [
        Decision::Allow,
        Decision::Always,
        Decision::Project,
        Decision::Deny,
    ]
    .into_iter()
    .map(decision_str)
    .collect();
    assert_eq!(names, ["allow", "always", "project", "deny"]);
    for name in names {
        assert_eq!(parse_decision(name).map(decision_str), Some(name));
    }
    assert_eq!(parse_decision("maybe"), None);
}

#[test]
fn a_missing_engine_reports_connect_failure_and_wakes_the_ui() {
    let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&woken);
    let launch = Launch::new("/nonexistent/dial-engine-for-tests");
    let mut engine = Engine::spawn(
        launch,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    let update = engine
        .updates
        .recv_timeout(Duration::from_secs(10))
        .expect("an update");
    assert!(matches!(update, Update::ConnectFailed(_)), "{update:?}");
    engine.shutdown();
    assert!(woken.load(Ordering::SeqCst) >= 1);
}

#[test]
fn presets_do_not_write_to_a_changed_session_or_split_the_model_and_thinking() {
    let main = || {
        Some(PresetModel {
            provider: "mlx".into(),
            model: "m".into(),
            thinking: Some("high".into()),
        })
    };
    let roles = json!({});
    let unsupported = apply_preset(
        &mut |_, _| panic!("no RPC on an unsupported engine"),
        "target",
        roles.clone(),
        main(),
        false,
        true,
    );
    assert!(unsupported.unwrap_err().contains("cannot change"));

    let mut calls = Vec::new();
    let changed = apply_preset(
        &mut |method, _| {
            calls.push(method.to_owned());
            Ok(json!({"session_id":"other"}))
        },
        "target",
        roles.clone(),
        main(),
        true,
        true,
    );
    assert!(changed.is_err());
    assert_eq!(calls, ["get_session_stats"]);

    for (main, supported, prepare, expected) in [
        (
            main(),
            true,
            true,
            Some(
                json!({"session_id":"target", "provider":"mlx", "model_id":"m", "level":"high", "prepare_local_model":true}),
            ),
        ),
        (
            Some(PresetModel {
                provider: "mlx".into(),
                model: "m".into(),
                thinking: None,
            }),
            true,
            false,
            Some(
                json!({"session_id":"target", "provider":"mlx", "model_id":"m", "level":"default"}),
            ),
        ),
        (None, false, false, None),
    ] {
        calls.clear();
        let next = apply_preset(
            &mut |method, _| {
                calls.push(method.to_owned());
                Ok(json!({"session_id":"target"}))
            },
            "target",
            roles.clone(),
            main,
            supported,
            prepare,
        )
        .unwrap();
        assert_eq!(next, expected);
        assert_eq!(
            calls,
            ["get_session_stats", "set_setting", "apply_settings"]
        );
    }
}

#[test]
fn a_type_context_an_older_engine_cannot_take_is_framed_in_the_text() {
    let briefing = "<type-context>\nBoard.\n</type-context>";
    let (_, _, params) = Command::Send {
        text: "make it warmer".into(),
        images: vec![],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
        type_context: Some(TypeScope::Framed(TypeContext {
            id: "inspiration".into(),
            briefing: briefing.into(),
        })),
        client_context: None,
        identity_context: None,
    }
    .request();
    assert_eq!(
        params["text"],
        format!("[[type:inspiration]]\n{briefing}\nmake it warmer")
    );
    assert!(params.get("type_context").is_none());
}

#[test]
fn a_modern_plain_turn_sends_null_and_keeps_an_exact_legacy_literal_as_typed() {
    // Ordinary modern turn: its multiline text is exactly the old framing shape, and it must reach the engine intact.
    let literal = "[[type:notes]]\n<type-context>\nlooks like framing\n</type-context>\nliteral";
    let (_, _, params) = Command::Send {
        text: literal.into(),
        images: vec![],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
        type_context: Some(TypeScope::Plain),
        client_context: None,
        identity_context: None,
    }
    .request();
    assert_eq!(params["text"], literal);
    assert_eq!(params["type_context"], Value::Null);
}

#[test]
fn an_engine_that_predates_the_field_gets_no_type_key_for_a_plain_turn() {
    let (_, _, params) = Command::Send {
        text: "hi".into(),
        images: vec![],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
        type_context: None,
        client_context: None,
        identity_context: None,
    }
    .request();
    assert_eq!(params["text"], "hi");
    assert!(params.get("type_context").is_none());
}
#[test]
fn a_structured_type_context_rides_beside_the_unchanged_text() {
    let briefing = "<type-context>\nBoard.\n</type-context>";
    let (purpose, method, params) = Command::Send {
        text: "make it warmer".into(),
        images: vec![],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
        type_context: Some(TypeScope::Typed(TypeContext {
            id: "inspiration".into(),
            briefing: briefing.into(),
        })),
        client_context: None,
        identity_context: None,
    }
    .request();
    assert_eq!((purpose, method), (Purpose::Turn, "send"));
    assert_eq!(params["text"], "make it warmer");
    assert_eq!(
        params["type_context"],
        json!({"id": "inspiration", "briefing": briefing})
    );
}

#[test]
fn client_context_serializes_when_present_and_is_omitted_when_empty() {
    let (_, _, empty_params) = Command::Send {
        text: "hi".into(),
        images: vec![],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
        type_context: None,
        client_context: Some(ClientContext::default()),
        identity_context: None,
    }
    .request();
    assert!(empty_params.get("client_context").is_none());

    let (_, _, params) = Command::Send {
        text: "fix this".into(),
        images: vec![],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
        type_context: None,
        client_context: Some(ClientContext {
            voice_mode: true,
            collab_mode: true,
            active_panel: Some("files".into()),
            active_file: Some(ClientFileFocus {
                path: "src/main.rs".into(),
                lines: Some((10, 20)),
                selection: None,
                dirty: Some(false),
            }),
            browser: Some(ClientBrowserFocus {
                url: "http://localhost:1420".into(),
                title: Some("Dial".into()),
                visible: Some(true),
            }),
        }),
        identity_context: None,
    }
    .request();
    assert_eq!(
        params["client_context"],
        json!({
            "voice_mode": true,
            "collab_mode": true,
            "active_panel": "files",
            "active_file": {
                "path": "src/main.rs",
                "lines": [10, 20],
                "dirty": false
            },
            "browser": {
                "url": "http://localhost:1420",
                "title": "Dial",
                "visible": true
            }
        })
    );
    let (_, _, listen_params) = Command::LiveListen {
        client_context: Some(ClientContext {
            voice_mode: true,
            collab_mode: true,
            active_panel: Some("browser".into()),
            active_file: None,
            browser: Some(ClientBrowserFocus {
                url: "http://localhost:1420".into(),
                title: None,
                visible: Some(true),
            }),
        }),
        identity_context: None,
    }
    .request();
    assert_eq!(
        listen_params["client_context"],
        json!({
            "voice_mode": true,
            "collab_mode": true,
            "active_panel": "browser",
            "browser": {
                "url": "http://localhost:1420",
                "visible": true
            }
        })
    );
    let (_, _, retry_params) = Command::Retry {
        client_context: Some(ClientContext {
            voice_mode: false,
            collab_mode: false,
            active_panel: Some("changes".into()),
            active_file: None,
            browser: None,
        }),
        identity_context: None,
    }
    .request();
    assert_eq!(
        retry_params["client_context"],
        json!({"active_panel": "changes"})
    );
    let (_, _, plain) = Command::Send {
        text: "hi".into(),
        images: vec![],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
        type_context: None,
        client_context: None,
        identity_context: None,
    }
    .request();
    assert!(
        plain.get("type_context").is_none(),
        "a plain prompt names no Type"
    );
    assert!(
        plain.get("client_context").is_none(),
        "a plain prompt omits client_context"
    );
}

#[test]
fn identity_context_serializes_on_send_retry_and_live_listen() {
    let identity = IdentityContext {
        id: "rust-lead".into(),
        name: "Rust Lead".into(),
        address_name: Some("Ferris".into()),
        description: Some("Systems focus".into()),
        agents_md: Some("Prefer explicit errors.".into()),
        resources_dir: Some("/tmp/identities/rust-lead".into()),
        files: vec![IdentityFileRef {
            name: "guide.pdf".into(),
            path: "/tmp/identities/rust-lead/files/guide.pdf".into(),
            kind: Some("pdf".into()),
            note: Some("Reference spec".into()),
            excerpt: None,
        }],
        links: vec![],
        docs: vec![],
    };
    let (_, _, send_params) = Command::Send {
        text: "hi".into(),
        images: vec![],
        live: None,
        inline_images: vec![],
        media: Vec::new(),
        type_context: None,
        client_context: None,
        identity_context: Some(identity.clone()),
    }
    .request();
    assert_eq!(send_params["identity_context"]["id"], "rust-lead");
    assert_eq!(
        send_params["identity_context"]["files"][0]["name"],
        "guide.pdf"
    );
    assert!(send_params["identity_context"].get("links").is_none());

    let (_, _, retry_params) = Command::Retry {
        client_context: None,
        identity_context: Some(identity.clone()),
    }
    .request();
    assert_eq!(retry_params["identity_context"]["name"], "Rust Lead");

    let (_, _, listen_params) = Command::LiveListen {
        client_context: None,
        identity_context: Some(identity),
    }
    .request();
    assert_eq!(listen_params["identity_context"]["address_name"], "Ferris");
    assert_eq!(
        listen_params["identity_context"]["agents_md"],
        "Prefer explicit errors."
    );
}

#[cfg(unix)]
#[test]
fn queued_commands_and_shutdown_wake_idle_poll_immediately() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("fake-dial");
    std::fs::write(
        &script,
        concat!(
            "#!/bin/sh\n",
            "printf '%s\\n' '{\"event\":\"ready\",\"session_id\":\"s1\",\"model\":\"m\",\"supported_protocol_versions\":[1],\"methods\":[\"state\",\"shutdown\"]}'\n",
            "while IFS= read -r line; do\n",
            "  case \"$line\" in\n",
            "    *'\"method\":\"shutdown\"'*) printf '%s\\n' '{\"id\":2,\"result\":{\"ok\":true}}'; exit 0 ;;\n",
            "    *'\"method\":\"state\"'*) printf '%s\\n' '{\"id\":1,\"result\":{\"ok\":true}}' ;;\n",
            "  esac\n",
            "done\n",
        ),
    )
    .expect("write fake dial script");
    let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");

    let mut engine = Engine::spawn(Launch::new(&script), Arc::new(|| {}));
    let update = engine
        .updates
        .recv_timeout(Duration::from_secs(5))
        .expect("connected update");
    assert!(matches!(update, Update::Connected(_)), "{update:?}");

    // Give the worker thread a moment to park inside `client.poll(POLL_WAIT)` (60s).
    thread::sleep(Duration::from_millis(50));

    let started = Instant::now();
    let rx = engine.rpc("state", json!({})).expect("queue rpc");
    let reply = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("rpc reply")
        .expect("rpc ok");
    assert_eq!(reply["ok"], true);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "command should wake POLL_WAIT immediately, took {:?}",
        started.elapsed()
    );

    thread::sleep(Duration::from_millis(50));
    let shutdown_started = Instant::now();
    engine.shutdown();
    assert!(
        shutdown_started.elapsed() < Duration::from_secs(5),
        "shutdown should wake POLL_WAIT immediately, took {:?}",
        shutdown_started.elapsed()
    );
}

#[cfg(unix)]
#[test]
fn a_confirmed_delete_of_a_missing_session_settles_as_deleted() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("fake-dial");
    std::fs::write(
        &script,
        r##"#!/bin/sh
printf '%s\n' '{"event":"ready","session_id":"s1","model":"m","supported_protocol_versions":[1],"methods":["delete_session","shutdown"]}'
n=0
while IFS= read -r line; do
  case "$line" in
    *'"method":"delete_session"'*)
      n=$((n+1))
      case "$line" in
        *'"session_id":"legacy"'*) printf '{"id":%d,"error":{"code":"not_found","message":"ambiguous missing session"}}\n' "$n" ;;
        *'"session_id":"gone"'*) case "$line" in
          *'"missing_ok":true'*) printf '{"id":%d,"result":{"session_id":"gone","deleted":false}}\n' "$n" ;;
          *) printf '{"id":%d,"error":{"code":"not_found","message":"missing_ok not requested"}}\n' "$n" ;;
        esac ;;
        *) printf '{"id":%d,"error":{"code":"busy","message":"session is open elsewhere"}}\n' "$n" ;;
      esac ;;
    *'"method":"shutdown"'*) printf '%s\n' '{"id":99,"result":{"ok":true}}'; exit 0 ;;
  esac
done
"##,
    )
    .expect("write fake dial script");
    let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");

    let mut engine = Engine::spawn(Launch::new(&script), Arc::new(|| {}));
    let update = engine
        .updates
        .recv_timeout(Duration::from_secs(5))
        .expect("connected update");
    assert!(matches!(update, Update::Connected(_)), "{update:?}");

    // A submitted delete reports its outcome to the caller and to the model from one settled reply.
    let gone = engine
        .submit(Command::DeleteSession("gone".into()))
        .expect("queue gone");
    let busy = engine
        .submit(Command::DeleteSession("busy".into()))
        .expect("queue busy");
    let legacy = engine
        .submit(Command::DeleteSession("legacy".into()))
        .unwrap();
    let gone = gone
        .recv_timeout(Duration::from_secs(5))
        .expect("gone reply");
    let absent = json!({"session_id": "gone", "deleted": false});
    assert_eq!(gone, Ok(absent.clone()));
    let busy = busy
        .recv_timeout(Duration::from_secs(5))
        .expect("busy reply");
    assert_eq!(busy.unwrap_err().to_string(), "session is open elsewhere");
    assert_eq!(
        legacy
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err()
            .to_string(),
        "ambiguous missing session"
    );

    let mut settled = Vec::new();
    while settled.len() < 3 {
        match engine.updates.recv_timeout(Duration::from_secs(5)) {
            Ok(Update::Message(Message::Response { method, result, .. }))
                if method == "delete_session" =>
            {
                settled.push(result.map_err(|error| error.code));
            }
            Ok(_) => {}
            Err(error) => panic!("no delete responses reached the model: {error}"),
        }
    }
    assert_eq!(
        settled,
        [
            Ok(absent),
            Err(Some("busy".to_owned())),
            Err(Some("not_found".to_owned()))
        ],
        "the model must see the same settled outcome as the caller"
    );
    engine.shutdown();
}

#[cfg(unix)]
#[test]
fn a_bulk_delete_larger_than_the_request_queue_waits_instead_of_failing() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("fake-dial");
    // Start reading late, so the pipe and then the bounded request queue really fill up.
    std::fs::write(
        &script,
        r##"#!/bin/sh
printf '%s\n' '{"event":"ready","session_id":"s1","model":"m","supported_protocol_versions":[1],"methods":["delete_session","shutdown"]}'
sleep 1
n=0
while IFS= read -r line; do
  case "$line" in
    *'"method":"delete_session"'*) n=$((n+1)); printf '{"id":%d,"result":{"deleted":true}}\n' "$n" ;;
    *'"method":"shutdown"'*) exit 0 ;;
  esac
done
"##,
    )
    .expect("write fake dial script");
    let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");

    let mut engine = Engine::spawn(Launch::new(&script), Arc::new(|| {}));
    let update = engine
        .updates
        .recv_timeout(Duration::from_secs(5))
        .expect("connected update");
    assert!(matches!(update, Update::Connected(_)), "{update:?}");

    let replies: Vec<_> = (0..40)
        .map(|n| {
            let id = format!("{n}-{}", "x".repeat(4096));
            engine.submit(Command::DeleteSession(id)).expect("queue")
        })
        .collect();
    for (n, reply) in replies.into_iter().enumerate() {
        let answer = reply
            .recv_timeout(Duration::from_secs(20))
            .expect("delete reply");
        assert_eq!(answer, Ok(json!({"deleted": true})), "delete {n}");
    }
    engine.shutdown();
}

#[cfg(unix)]
#[test]
fn rpc_replies_keep_error_codes_and_protect_runtime_installs() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("fake-dial");
    std::fs::write(
        &script,
        r##"#!/bin/sh
printf '%s\n' '{"event":"ready","session_id":"s1","model":"m","supported_protocol_versions":[1],"methods":["doctor","share_session","state","runtime_update","shutdown"]}'
n=0
pending=
reply() { n=$((n+1)); printf '{"id":%d,"error":{"code":"%s","message":"%s"}}\n' "$n" "$1" "$2"; }
while IFS= read -r line; do
  case "$line" in
    *'"method":"doctor"'*) reply unknown_method 'unknown RPC method' ;;
    *'"method":"share_session"'*) reply unknown_method 'not served here' ;;
    *'"method":"state"'*)
      if [ -n "$pending" ]; then
        printf '{"id":%d,"error":{"code":"conflict","message":"review needs renewal"}}\n' "$pending"
        pending=
      fi
      reply busy 'agent busy' ;;
    *'"method":"runtime_update"'*) n=$((n+1)); pending=$n ;;
    *'"method":"shutdown"'*) printf '%s\n' '{"id":99,"result":{"ok":true}}'; exit 0 ;;
  esac
done
"##,
    )
    .expect("write fake dial script");
    let mut perms = std::fs::metadata(&script).expect("metadata").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).expect("chmod");

    let engine = Engine::spawn(Launch::new(&script), Arc::new(|| {}));
    let update = engine
        .updates
        .recv_timeout(Duration::from_secs(5))
        .expect("connected update");
    assert!(matches!(update, Update::Connected(_)), "{update:?}");

    for (method, expected, unsupported) in [
        // Not in the handshake's method list: the client refuses without sending.
        (
            "commit_preview",
            "unknown RPC method: the engine does not serve `commit_preview` on this connection",
            true,
        ),
        // Listed, but the engine answers with the `unknown_method` code.
        ("doctor", "unknown RPC method", true),
        ("share_session", "unknown RPC method: not served here", true),
        // Any other refusal is a real error, never a reason to fall back.
        ("state", "agent busy", false),
    ] {
        let error = engine
            .rpc(method, json!({}))
            .expect("queue rpc")
            .recv_timeout(Duration::from_secs(5))
            .expect("rpc reply")
            .expect_err(method);
        assert_eq!(error.to_string(), expected, "{method}");
        assert_eq!(
            method_unsupported(&error.to_string()),
            unsupported,
            "{method}"
        );
    }

    // The fixture holds the apply reply until we let the worker process another request. Until
    // then, reconnect and tab cleanup must not interrupt the installer, even off screen.
    use crate::{
        model::Model,
        tabs::{Route, Tab, Tabs},
    };
    let mut tabs = Tabs::new(Tab::new(Model::starting(), Some(engine)));
    let apply = tabs
        .active()
        .engine
        .as_ref()
        .unwrap()
        .rpc(
            "runtime_update",
            json!({"action":"apply", "id":"runtime", "receipt":"reviewed"}),
        )
        .unwrap();
    assert!(tabs.active().protects_work());
    assert_eq!(tabs.route_new(), Route::Spawn);
    tabs.open(Tab::new(Model::starting(), None));
    assert!(tabs.close_idle().is_empty());

    let original = tabs.get_mut(0).unwrap().engine.as_ref().unwrap();
    let state = original.rpc("state", json!({})).unwrap();
    let error = apply
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    assert_eq!(
        serde_json::to_value(error).unwrap(),
        json!({ "code": "conflict", "message": "review needs renewal" }),
    );
    assert!(state.recv_timeout(Duration::from_secs(5)).unwrap().is_err());
    assert_eq!(
        tabs.close_idle().len(),
        1,
        "the installer has answered, so the old tab can close"
    );
}

#[cfg(unix)]
#[test]
fn preset_worker_keeps_its_session_until_the_confirmed_model_is_projected() {
    use crate::{
        model::Model,
        tabs::{Route, Tab, Tabs},
    };
    use std::{fs, os::unix::fs::PermissionsExt};

    for outcome in ["success", "rejected", "disconnect"] {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("dial");
        fs::write(&script, r##"#!/bin/sh
printf '%s\n' '{"event":"ready","session_id":"s1","model":"old","supported_protocol_versions":[1],"methods":["get_session_stats","set_setting","apply_settings","get_settings","set_model_selection","state","shutdown"],"features":{"prepare_local_model":true}}'
n=0
model=old
level=low
wait_for() {
  touch "$0.$1"
  i=0
  while [ ! -e "$0.$1.go" ] && [ "$i" -lt 500 ]; do sleep .01; i=$((i+1)); done
}
while IFS= read -r line; do
  n=$((n+1))
  case "$line" in
    *'"method":"get_session_stats"'*) printf '{"id":%s,"result":{"session_id":"s1"}}\n' "$n" ;;
    *'"method":"set_setting"'*) printf '{"id":%s,"result":{"saved":true}}\n' "$n" ;;
    *'"method":"apply_settings"'*) printf '{"id":%s,"result":{}}\n' "$n" ;;
    *'"method":"get_settings"'*) printf '{"id":%s,"result":{"settings":[]}}\n' "$n" ;;
    *'"method":"set_model_selection"'*)
      wait_for preparing
      case "$(cat "$0.outcome")" in
        success) model=new; level=high ;;
        rejected) printf '{"id":%s,"error":{"message":"cannot load new model"}}\n' "$n"; continue ;;
        disconnect) exit 0 ;;
      esac
      printf '{"id":%s,"result":{"provider":"mlx","model_id":"%s","thinking":{"level":"%s"},"local_ready":true}}\n' "$n" "$model" "$level" ;;
    *'"method":"state"'*)
      wait_for projecting
      printf '{"id":%s,"result":{"session_id":"s1","current_model":{"provider":"mlx","model_id":"%s","thinking":{"level":"%s"}}}}\n' "$n" "$model" "$level" ;;
    *'"method":"shutdown"'*) printf '{"id":%s,"result":{}}\n' "$n"; exit 0 ;;
  esac
done
"##).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(script.with_extension("outcome"), outcome).unwrap();
        let engine = Engine::spawn(Launch::new(&script), Arc::new(|| {}));
        let ready = engine.updates.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(ready, Update::Connected(_)), "{ready:?}");
        let mut owner = Tab::new(Model::starting(), Some(engine));
        owner.apply(ready);
        let reply = owner
            .apply_preset(
                "s1".into(),
                Some("fast".into()),
                json!({}),
                Some(PresetModel {
                    provider: "mlx".into(),
                    model: "new".into(),
                    thinking: Some("high".into()),
                }),
            )
            .unwrap();
        let mut tabs = Tabs::new(owner);

        let await_marker = |marker| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !script.with_extension(marker).exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "missing marker {marker}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        };
        await_marker("preparing");
        assert!(
            tabs.active_mut()
                .submit_prompt(Command::Retry {
                    client_context: None,
                    identity_context: None
                })
                .is_err()
        );
        assert!(tabs.active().transitioning());
        assert_eq!(tabs.route_new(), Route::Spawn);
        let edit = Command::SetThinking {
            session_id: "s1".into(),
            level: "low".into(),
        };
        let (sent, _receipt) = tabs.active_mut().queue_edit(edit.clone()).unwrap();
        let withdrawn = tabs.active_mut().cancel_edit(&edit);
        fs::write(script.with_extension("preparing.go"), "").unwrap();
        assert!(
            sent.is_none() && withdrawn,
            "an independent reasoning edit must wait behind a preset"
        );
        tabs.open(Tab::new(Model::starting(), None));

        if outcome != "disconnect" {
            await_marker("projecting");
            let still_waiting = matches!(
                reply.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            let retained = tabs.close_idle().is_empty();
            fs::write(script.with_extension("projecting.go"), "").unwrap();
            assert!(still_waiting, "preset replied before its model projection");
            assert!(retained);
        }
        assert!(matches!(reply.try_recv(), Err(mpsc::TryRecvError::Empty)));
        let old = tabs.get_mut(0).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let update = old
                .engine
                .as_ref()
                .unwrap()
                .updates
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            old.apply(update);
            if !old.transitioning()
                && (old.model.current_model.is_some() || outcome == "disconnect")
            {
                break;
            }
        }
        let result = reply.recv_timeout(Duration::from_secs(5));
        match outcome {
            "success" => assert!(result.unwrap().is_ok()),
            "rejected" => {
                let error = result.unwrap().unwrap_err().to_string();
                assert!(
                    error.contains("Role defaults were saved")
                        && error.contains("cannot load new model"),
                    "{error}"
                );
            }
            _ => assert_eq!(result, Err(mpsc::RecvTimeoutError::Disconnected)),
        }
        if outcome != "disconnect" {
            let current = old.model.current_model.as_ref().unwrap();
            let expected = if outcome == "success" {
                ("new", Some("high"))
            } else {
                ("old", Some("low"))
            };
            assert_eq!(
                (current.model_id.as_str(), current.thinking.as_deref()),
                expected
            );
        }
        assert!(tabs.active().model.current_model.is_none());
        assert_eq!(tabs.close_idle().len(), 1);
    }
}

#[cfg(unix)]
#[test]
fn recovery_waits_for_busy_engine() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("dial");
    std::fs::write(&script, r#"#!/bin/sh
printf '%s\n' '{"event":"ready","session_id":"s1","supported_protocol_versions":[1],"methods":["recovery_snapshot","state","shutdown"]}'
n=0
attempt=0
while IFS= read -r line; do
    n=$((n+1))
    case "$line" in
        *'"method":"recovery_snapshot"'*)
            attempt=$((attempt+1))
            case "$attempt" in
                1) printf '{"id":%s,"error":{"code":"busy","message":"agent busy; use steer, abort or approve"}}\n' "$n" ;;
                2) printf '{"id":%s,"error":{"code":"busy","message":"wait for workers before recovering a consistent conversation"}}\n' "$n" ;;
                3) printf '{"id":%s,"result":{"session_id":"s1","busy":false}}\n' "$n" ;;
                *) exit 1 ;;
            esac ;;
        *'"method":"state"'*) printf '{"id":%s,"result":{"busy":true}}\n' "$n" ;;
        *'"method":"shutdown"'*) printf '{"id":%s,"result":{}}\n' "$n"; exit 0 ;;
        *) exit 1 ;;
    esac
done
"#).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let engine = Engine::spawn(Launch::new(&script), Arc::new(|| {}));
    let wait = Duration::from_secs(5);
    assert!(matches!(
        engine.updates.recv_timeout(wait).unwrap(),
        Update::Connected(_)
    ));
    let recovery = engine.submit(Command::Recover).unwrap();
    let Update::Requested {
        command: Command::Recover,
        id,
    } = engine.updates.recv_timeout(wait).unwrap()
    else {
        panic!("missing recovery request");
    };
    let state = engine.rpc("state", json!({})).unwrap();
    assert_eq!(state.recv_timeout(wait).unwrap().unwrap()["busy"], true);
    assert_eq!(
        recovery.recv_timeout(wait).unwrap().unwrap()["session_id"],
        "s1"
    );
    loop {
        match engine.updates.recv_timeout(wait).unwrap() {
            Update::Message(Message::Response {
                id: actual,
                method,
                result,
            }) if method == "recovery_snapshot" => {
                assert_eq!(actual, id);
                assert!(result.is_ok());
                break;
            }
            Update::Requested {
                command: Command::Recover,
                ..
            } => panic!("duplicate logical recovery"),
            _ => {}
        }
    }
}

#[cfg(unix)]
#[test]
fn recovery_stops_on_session_change_disconnect_or_terminal_busy() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let wait = Duration::from_secs(5);
    for mode in ["switch", "disconnect", "journal"] {
        let script = dir.path().join(mode);
        std::fs::write(&script, r#"#!/bin/sh
printf '%s\n' '{"event":"ready","session_id":"s1","supported_protocol_versions":[1],"methods":["recovery_snapshot","shutdown"]}'
IFS= read -r line || exit 1
case "${0##*/}" in
    journal) printf '%s\n' '{"id":1,"error":{"code":"busy","message":"Another writer owns the journal"}}' ;;
    *) printf '%s\n' '{"id":1,"error":{"code":"busy","message":"agent busy; use steer, abort or approve"}}' ;;
esac
case "${0##*/}" in
    disconnect) exit 0 ;;
    switch) printf '%s\n' '{"event":"active_session","session_id":"s2"}' '{"event":"active_session","session_id":"s1"}' ;;
esac
IFS= read -r line || exit 0
case "$line" in
    *'"method":"shutdown"'*) printf '%s\n' '{"id":2,"result":{}}' ;;
    *) printf '%s\n' '{"id":2,"result":{"session_id":"s1"}}' ;;
esac
"#).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let engine = Engine::spawn(Launch::new(&script), Arc::new(|| {}));
        assert!(matches!(
            engine.updates.recv_timeout(wait).unwrap(),
            Update::Connected(_)
        ));
        let reply = engine.submit(Command::Recover).unwrap();
        let Update::Requested {
            command: Command::Recover,
            id,
        } = engine.updates.recv_timeout(wait).unwrap()
        else {
            panic!("missing recovery request");
        };
        if mode == "disconnect" {
            assert!(matches!(
                reply.recv_timeout(wait),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
            assert!(matches!(
                engine.updates.recv_timeout(wait).unwrap(),
                Update::Message(Message::Disconnected { .. })
            ));
        } else {
            let error = reply.recv_timeout(wait).unwrap().unwrap_err();
            let expected = if mode == "switch" {
                "The active session changed during recovery"
            } else {
                "Another writer owns the journal"
            };
            assert_eq!(error.to_string(), expected);
            loop {
                match engine.updates.recv_timeout(wait).unwrap() {
                    Update::Message(Message::Response {
                        id: actual, result, ..
                    }) => {
                        assert_eq!(actual, id);
                        assert_eq!(result.unwrap_err().message, expected);
                        break;
                    }
                    Update::Message(Message::Event(_)) => {}
                    _ => panic!("unexpected recovery update"),
                }
            }
        }
    }
}

#[test]
fn live_prompt_instructions_and_guide_apply_only_to_wire_request() {
    for guide in [false, true] {
        let command = Command::Send {
            type_context: None,
            client_context: None,
            identity_context: None,
            text: "Next?".into(),
            images: vec!["screen.jpg".into()],
            live: Some(LivePrompt {
                guide,
                instruction: "Observe the screen".into(),
            }),
            inline_images: vec![],
            media: vec![],
        };
        let (_, method, params) = command.request();
        assert_eq!(method, "send");
        assert_eq!(params["text"], "Next?\n\nObserve the screen");
        assert_eq!(
            params.get("no_tools"),
            guide.then_some(json!(true)).as_ref()
        );
        assert_eq!(params.get("literal"), guide.then_some(json!(true)).as_ref());
        assert!(matches!(command, Command::Send {text, ..} if text == "Next?"));
    }
}
