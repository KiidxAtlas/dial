use super::*;
use serde_json::json;
use tauri::{WebviewWindowBuilder, ipc::InvokeBody, test, webview::InvokeRequest};

#[test]
fn replay_screen_and_sound_share_one_request_even_when_access_stays_denied() {
    let requested = std::sync::Once::new();
    let mut prompts = 0;
    for (granted, expected) in [(true, 0), (false, 1), (false, 1), (true, 1)] {
        request_missing_screen_access(&requested, granted, || prompts += 1);
        assert_eq!(prompts, expected);
    }
}

#[test]
fn replay_permission_only_for_explicit_screen_or_sound_enable() {
    for (key, expected) in [
        ("replay.enabled", true),
        ("replay.audio", true),
        ("replay.microphone", false),
        ("replay.seconds", false),
    ] {
        for value in [true, false] {
            let write = engine::SettingsWrite::Set {
                key: key.into(),
                value: value.into(),
                linked: Default::default(),
            };
            assert_eq!(requests_screen_access(&write), expected && value, "{key}");
        }
        assert!(!requests_screen_access(&engine::SettingsWrite::Reset {
            key: key.into(),
        }));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use crate::provider;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
#[ignore = "requires DIAL_TEST_ENGINE pointing to a built Engine"]
fn private_chats_send_and_reopen_the_exact_saved_journal() {
    use std::{fs, net::TcpListener};

    // Run in an isolated child rather than changing the parallel test process's environment.
    const FIXTURE: &str = "DIAL_TEST_DESKTOP_STARTUP_FIXTURE";
    let fixture = match std::env::var_os(FIXTURE) {
        Some(path) => PathBuf::from(path),
        None => {
            let dir = tempfile::tempdir().unwrap();
            let auth = dir.path().join("subscription auth");
            fs::create_dir(&auth).unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "app::session_tests::private_chats_send_and_reopen_the_exact_saved_journal",
                    "--ignored",
                    "--nocapture",
                ])
                .env(FIXTURE, dir.path())
                .env("DIAL_SUBSCRIPTION_AUTH_HOME", auth)
                .env("DIAL_NO_BROWSER", "1")
                .env("NO_PROXY", "127.0.0.1")
                .status()
                .unwrap();
            assert!(
                status.success(),
                "isolated Desktop backend fixture: {status}"
            );
            return;
        }
    };

    const WAIT: Duration = Duration::from_secs(40);
    let program = PathBuf::from(std::env::var_os("DIAL_TEST_ENGINE").expect("DIAL_TEST_ENGINE"));
    let program = program.canonicalize().unwrap();
    let project = fixture.join("project with spaces");
    let home = fixture.join("dial home");
    for path in [&project, &home] {
        fs::create_dir(path).unwrap();
    }
    let project = project.canonicalize().unwrap();
    let root = project.to_str().unwrap();
    fs::write(
        project.join("notes.txt"),
        "Fixture context for the first chat.\n",
    )
    .unwrap();
    let video = include_bytes!("../../../scripts/fixtures/transcript.mp4");
    let encoded_video = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, video);
    let data_url = format!("data:video/mp4;base64,{encoded_video}");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    fs::write(home.join("config.toml"), format!(
        "model = 'scripted'\napproval = 'ask'\nintegrations = []\n[assistance]\ncompact_tools = false\n[improve]\nenabled = false\n[verification]\nenabled = false\n[endpoint]\nbase_url = 'http://{}/v1'\n\
         [model_profiles.scripted]\nprovider = 'endpoint'\nmodel = 'scripted'\nreasoning_effort = 'low'\n\
         [model_profiles.scripted.capabilities]\nreasoning = 'openai-effort'\nreasoning_efforts = ['low','high']\n",
        listener.local_addr().unwrap(),
    )).unwrap();
    // The engine reads native-media capability from the discovered model catalog.
    let cache = home.join("cache");
    fs::create_dir(&cache).unwrap();
    fs::write(cache.join("model-catalog.json"), json!({"fixture": [{
        "selection": {"provider":"endpoint", "model":"scripted", "base_url":format!("http://{}/v1", listener.local_addr().unwrap())},
        "label":"scripted", "source":"endpoint", "available":true, "metadata":{"video":true},
    }]}).to_string()).unwrap();
    let (stalled, reached_provider) = mpsc::channel();
    let (release_provider, released) = mpsc::channel();
    let (observed, requests) = mpsc::channel();
    let provider = thread::spawn(move || {
        provider::scripted_provider(
            listener,
            [
                json!({"role":"assistant","tool_calls":[{"index":0,"id":"read-fixture-context","type":"function","function":{
                    "name":"read","arguments":json!({"path":"notes.txt"}).to_string()
                }}]}),
                json!({"role":"assistant","content":"Answer belonging to first chat"}),
                json!({"role":"assistant","content":"Answer belonging to second chat"}),
            ],
            Some((stalled, released)),
            None,
            move |request| {
                observed.send(request.clone()).unwrap();
            },
        )
    });
    let descriptor = home.join("rpc-service.json");
    assert!(!descriptor.exists());
    let mut shared = project_tests::test_shared(Source::Engine {
        program: program.clone(),
        origin: launcher::EngineOrigin::Flag,
        args: vec![],
    });
    shared.dial_home = Some(home.clone());
    *shared.selected.lock().unwrap() = Some(SelectedEngine {
        program: program.clone(),
        browser_warning: None,
    });
    let (wake, events) = mpsc::channel();
    *shared.wake.lock().unwrap() = wake;
    shared.open(&project).unwrap();
    let identities = crate::identities::Store::new(Some(fixture.join("identities")));
    let atlas = identities
        .create(
            "Atlas Smith",
            Some("Addressed identity fixture"),
            None,
            None,
        )
        .unwrap()
        .def
        .id;
    let usual = identities.create("Usual", None, None, None).unwrap().def.id;
    let app = test::mock_builder()
        .manage(shared)
        .manage(crate::types::Store::new(None))
        .manage(identities)
        .manage(crate::browser::Browser::default())
        .invoke_handler(tauri::generate_handler![send_prompt])
        .build(test::mock_context(test::noop_assets()))
        .unwrap();
    let shared = app.state::<Shared>();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let until = |check: &mut dyn FnMut(&Inner) -> bool| {
        let deadline = Instant::now() + WAIT;
        loop {
            let (done, closed) = {
                let mut inner = shared.lock();
                let (_, closed, _, _) =
                    shared.drain_sessions(&mut inner, None, None, None, &|_| {});
                (check(&inner), closed)
            };
            retire(closed, &shared);
            if done {
                break;
            }
            if events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .is_err()
                || Instant::now() >= deadline
            {
                panic!(
                    "Desktop tab did not reach expected state: {:?}\n{}",
                    shared.lock().sessions.tabs().active().model.connection(),
                    std::backtrace::Backtrace::force_capture(),
                );
            }
        }
    };
    let send = |text: &str| {
        shared
            .lock()
            .sessions
            .tabs_mut()
            .active_mut()
            .submit_prompt(Command::Send {
                text: text.into(),
                images: vec![],
                live: None,
                inline_images: vec![],
                media: vec![],
                type_context: None,
                client_context: None,
                identity_context: None,
            })
            .unwrap()
    };
    let ready = |inner: &Inner| {
        let tab = inner.sessions.tabs().active();
        tab.model.can_send() && !tab.transitioning()
    };
    let answer = |tab: &Tab, expected: &str| {
        tab.model.conversation.entries().iter().any(|entry|
        matches!(entry, dial_client::Entry::Assistant(row) if row.text.contains(expected)))
    };
    until(&mut ready.clone());
    let first = shared
        .lock()
        .sessions
        .tabs()
        .active()
        .session()
        .unwrap()
        .to_owned();
    let identities = app.state::<crate::identities::Store>();
    identities
        .select(root, &first, Some(usual.clone()), false)
        .unwrap();
    let engine_id = shared.lock().sessions.tabs().active().id;
    let receipt: PromptReceipt = test::get_ipc_response(
        &webview,
        InvokeRequest {
            cmd: "send_prompt".into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: InvokeBody::Json(json!({
                "workspaceRoot": root,
                "expectSession": {"sessionId": first, "engineId": engine_id},
                "text": "@{atlas smith} First chat prompt",
                "images": [], "inlineImages": [],
                "documents": [{"name": "demo.mp4", "data": encoded_video, "prepare": "native"}],
            })),
            headers: Default::default(),
            invoke_key: test::INVOKE_KEY.into(),
        },
    )
    .unwrap()
    .deserialize()
    .unwrap();
    assert_eq!(receipt.identity_id.as_deref(), Some(atlas.as_str()));
    assert_eq!(
        identities.selected_identity(root, &first).unwrap(),
        Some(Some(usual))
    );
    let displayed = receipt.displayed.unwrap();
    assert!(displayed.starts_with("@{atlas smith} First chat prompt\n\nAttached files"));
    assert!(displayed.contains("Sent to the model as video input: original recording."));
    let saved_video = displayed
        .lines()
        .find_map(|s| s.strip_prefix("- `")?.strip_suffix('`'))
        .unwrap();
    assert_eq!(fs::read(project.join(saved_video)).unwrap(), video);
    let request = requests.recv_timeout(WAIT).unwrap();
    assert!(request.to_string().contains("Addressed identity fixture"));
    let parts = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .collect::<Vec<_>>();
    assert!(parts.iter().any(|part| part["text"] == displayed));
    assert!(
        parts
            .iter()
            .any(|part| part["type"] == "video_url" && part["video_url"]["url"] == data_url)
    );
    let follow_up = requests.recv_timeout(WAIT).unwrap();
    let messages = follow_up["messages"].as_array().unwrap();
    assert!(
        messages.iter().any(|message| message["role"] == "tool"
            && message["content"]
                .to_string()
                .contains("Fixture context for the first chat.")),
        "unexpected scripted follow-up: {:?}",
        messages
            .iter()
            .rev()
            .take(3)
            .map(|m| (m["role"].as_str(), m["content"].as_str()))
            .collect::<Vec<_>>()
    );
    until(&mut |inner| {
        let tab = inner.sessions.tabs().active();
        tab.model.can_send() && answer(tab, "Answer belonging to first chat")
    });
    let (created, receipt) = mpsc::channel();
    start_session(
        &shared,
        root,
        Some(&first),
        false,
        false,
        false,
        Some(created),
    )
    .unwrap();
    until(&mut |inner| {
        let tab = inner.sessions.tabs().active();
        ready(inner) && tab.session().is_some_and(|id| id != first)
    });
    let second = receipt.try_recv().unwrap().unwrap();
    assert_ne!(second, first);
    assert_eq!(
        shared.lock().sessions.tabs().active().session(),
        Some(second.as_str())
    );
    send("Second chat prompt");
    until(&mut |inner| {
        let tab = inner.sessions.tabs().active();
        tab.model.can_send() && answer(tab, "Answer belonging to second chat")
    });

    // A live provider stream keeps the selected worker occupied until the cold worker is Ready.
    let original_worker = shared.lock().sessions.tabs().active().id;
    send("Hold the second chat open");
    // Even before the model sees a turn-running event, a queued send makes the source unsafe.
    assert_eq!(
        start_duplicate(&shared, root, second.clone()).unwrap_err(),
        "Wait for that chat to finish before duplicating"
    );
    reached_provider
        .recv_timeout(WAIT)
        .expect("second worker never reached the held provider stream");
    let held = requests.try_iter().last().expect("missing held request");
    assert!(
        held["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["role"] == "user"
                && message["content"] == "Hold the second chat open")
    );
    until(&mut |inner| {
        let tab = inner.sessions.tabs().active();
        tab.model.conversation.turn_running()
    });

    start_duplicate(&shared, root, first.clone()).unwrap();
    until(&mut |inner| {
        let tab = inner.sessions.tabs().active();
        ready(inner) && answer(tab, "Answer belonging to first chat")
    });
    {
        let inner = shared.lock();
        let tabs = inner.sessions.tabs();
        let copy = tabs.active();
        assert_ne!(copy.id, original_worker);
        assert!(copy.session().is_some_and(|id| id != first && id != second));
        assert!(!answer(copy, "Answer belonging to second chat"));
        assert!(
            copy.model.conversation.entries().iter().any(
                |entry| matches!(entry, dial_client::Entry::User(row) if row.text == displayed)
            )
        );
        let original = tabs.iter().find(|tab| tab.id == original_worker).unwrap();
        assert_eq!(original.session(), Some(second.as_str()));
        assert!(original.model.conversation.turn_running());
    }
    assert!(matches!(
        resume_once(app.handle(), &shared, &second, Some(root)).unwrap(),
        Some(ResumePlacement::Local)
    ));
    assert_eq!(shared.lock().sessions.tabs().active().id, original_worker);

    let (created, receipt) = mpsc::channel();
    start_session(
        &shared,
        root,
        Some(&second),
        false,
        true,
        false,
        Some(created),
    )
    .unwrap();
    until(&mut ready.clone());
    let third = receipt.try_recv().unwrap().unwrap();
    let titles = [
        (&first, "Renamed closed chat"),
        (&second, "Renamed running chat"),
    ];
    {
        let inner = shared.lock();
        let tabs = inner.sessions.tabs();
        assert_ne!(tabs.active().id, original_worker);
        assert_eq!(tabs.active().session(), Some(third.as_str()));
        assert_ne!(third, first);
        assert_ne!(third, second);
        let original = tabs.iter().find(|tab| tab.id == original_worker).unwrap();
        assert_eq!(original.session(), Some(second.as_str()));
        assert!(original.model.conversation.turn_running());
        assert!(original.model.rename_session_supported);
    }
    for (id, title) in titles {
        let reply = {
            let inner = shared.lock();
            let original = inner
                .sessions
                .tabs()
                .iter()
                .find(|tab| tab.id == original_worker)
                .unwrap();
            original
                .engine
                .as_ref()
                .unwrap()
                .rpc("rename_session", json!({"session_id": id, "title": title}))
                .unwrap()
        };
        let renamed = reply
            .recv_timeout(WAIT)
            .expect("rename did not reply with the original turn held")
            .unwrap();
        assert_eq!(renamed["session_id"], json!(id));
        assert_eq!(renamed["title"], title);
    }
    let state = {
        let inner = shared.lock();
        let original = inner
            .sessions
            .tabs()
            .iter()
            .find(|tab| tab.id == original_worker)
            .unwrap();
        original
            .engine
            .as_ref()
            .unwrap()
            .rpc("state", json!({}))
            .unwrap()
    }
    .recv_timeout(WAIT)
    .unwrap()
    .unwrap();
    assert_eq!(state["session_id"], second);
    assert_eq!(state["title"], "Renamed running chat");
    assert_eq!(state["busy"], true);
    release_provider.send(()).unwrap();
    provider.join().unwrap();

    for tab in shared.lock().sessions.tabs_mut().iter_mut() {
        tab.engine.as_mut().unwrap().shutdown();
    }

    let mut shared = project_tests::test_shared(Source::Engine {
        program: program.clone(),
        origin: launcher::EngineOrigin::Flag,
        args: vec![],
    });
    shared.dial_home = Some(home);
    *shared.selected.lock().unwrap() = Some(SelectedEngine {
        program,
        browser_warning: None,
    });
    let (wake, events) = mpsc::channel();
    *shared.wake.lock().unwrap() = wake;
    shared.open(&project).unwrap();
    let deadline = Instant::now() + WAIT;
    let mut requested = false;
    loop {
        let (connected, reopened, closed) = {
            let mut inner = shared.lock();
            let (_, closed, _, _) = shared.drain_sessions(&mut inner, None, None, None, &|_| {});
            let tab = inner.sessions.tabs().active();
            assert!(
                !matches!(tab.model.connection(), crate::model::Connection::Failed(_)),
                "{:?}",
                tab.model.connection()
            );
            let connected = tab.model.can_send();
            (
                connected,
                connected
                    && tab.session() == Some(&first)
                    && answer(tab, "Answer belonging to first chat"),
                closed,
            )
        };
        retire(closed, &shared);
        if reopened {
            break;
        }
        if connected && !requested {
            assert!(matches!(
                resume_once(app.handle(), &shared, &first, Some(root)).unwrap(),
                Some(ResumePlacement::Local)
            ));
            requested = true;
        }
        events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("exact private reopen did not settle");
        assert!(Instant::now() < deadline);
    }
    assert!(
        shared
            .lock()
            .sessions
            .tabs()
            .active()
            .model
            .conversation
            .entries()
            .iter()
            .any(|entry| matches!(entry, dial_client::Entry::User(row) if row.text == displayed))
    );
    let resolved = files::resolve(&project, saved_video).unwrap();
    assert_eq!(
        attachments::read_transcript_video(&resolved).unwrap(),
        data_url
    );
    let list_reply = shared
        .lock()
        .sessions
        .tabs()
        .active()
        .engine
        .as_ref()
        .unwrap()
        .rpc("list_sessions", json!({}))
        .unwrap();
    let listed = list_reply.recv_timeout(WAIT).unwrap().unwrap();
    for (id, title) in titles {
        let row = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["session_id"].as_str() == Some(id))
            .expect("renamed chat missing after reconnect");
        assert_eq!(row["title"], title);
    }
    assert!(
        !descriptor.exists(),
        "ordinary chats must not start a broker"
    );
}

#[test]
fn model_and_effort_commands_reject_a_replaced_worker_with_the_same_session() {
    let shared = project_tests::test_shared(Source::Preview(Preview::Empty));
    let root = "/projects/scope-test";
    shared.open(Path::new(root)).unwrap();
    let connected = || {
        let mut model = Model::starting();
        model.conversation.load_history(Some("same-session"), &[]);
        Tab::new(model, None)
    };
    let original = connected();
    let scope = json!({"sessionId":"same-session", "engineId":original.id});
    *shared.lock().sessions.tabs_mut().active_mut() = connected();
    let app = test::mock_builder()
        .manage(shared)
        .invoke_handler(tauri::generate_handler![set_model, set_thinking])
        .build(test::mock_context(test::noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    for (cmd, body) in [
        (
            "set_model",
            json!({"workspaceRoot":root, "expectSession":scope, "provider":"test", "modelId":"new", "inventory":false}),
        ),
        (
            "set_thinking",
            json!({"workspaceRoot":root, "expectSession":scope, "level":"high"}),
        ),
    ] {
        let reply = test::get_ipc_response(
            &webview,
            InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: test::INVOKE_KEY.into(),
            },
        );
        assert_eq!(
            reply.unwrap_err(),
            json!(crate::tabs::SCOPE_CHANGED),
            "{cmd}"
        );
    }
}

#[test]
fn session_actions_reject_a_replaced_worker_with_the_same_session() {
    let shared = project_tests::test_shared(Source::Preview(Preview::Empty));
    let root = "/projects/control-test";
    shared.open(Path::new(root)).unwrap();
    let worker = || {
        let mut model = Model::starting();
        model.conversation.load_history(Some("same-session"), &[]);
        Tab::new(model, None)
    };
    let original = worker();
    *shared.lock().sessions.tabs_mut().active_mut() = worker();
    let app = test::mock_builder()
        .manage(shared)
        .manage(crate::types::Store::new(None))
        .manage(crate::identities::Store::new(None))
        .manage(crate::browser::Browser::default())
        .invoke_handler(tauri::generate_handler![
            abort,
            approve,
            set_approval,
            question_presented,
            answer_question,
            send_prompt,
            steer,
            undo_turn,
            export_session,
            retry_turn,
            compact_session
        ])
        .build(test::mock_context(test::noop_assets()))
        .unwrap();
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    for (cmd, extra) in [
        ("abort", json!({})),
        ("approve", json!({"approvalId":"a1", "decision":"allow"})),
        ("set_approval", json!({"mode":"ask"})),
        ("question_presented", json!({"questionId":"q1"})),
        (
            "answer_question",
            json!({"questionId":"q1", "reply":"cancel", "answers":[]}),
        ),
        (
            "send_prompt",
            json!({"text":"stay in the old worker", "images":[], "inlineImages":[]}),
        ),
        ("steer", json!({"text":"stay in the old worker"})),
        ("undo_turn", json!({})),
        (
            "export_session",
            json!({"path":format!("{root}/report.md")}),
        ),
        ("retry_turn", json!({})),
        ("compact_session", json!({})),
    ] {
        let mut body = extra;
        body["workspaceRoot"] = json!(root);
        body["expectSession"] = json!({"sessionId":"same-session", "engineId":original.id});
        let reply = test::get_ipc_response(
            &webview,
            InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: test::INVOKE_KEY.into(),
            },
        );
        assert_eq!(
            reply.err(),
            Some(json!(crate::tabs::SCOPE_CHANGED)),
            "{cmd}"
        );
    }
}

#[test]
fn settings_snapshot_follows_worker_and_hides_while_opening_or_recovering() {
    let shared = project_tests::test_shared(Source::Preview(Preview::Empty));
    shared.open(Path::new("/projects/settings-a")).unwrap();
    let original = {
        let mut inner = shared.lock();
        let tab = inner.sessions.tabs_mut().active_mut();
        tab.model.settings_view = Some(Arc::new(SettingsView {
            saved_revision: 7,
            tabs: vec!["A".into()],
            settings: vec![],
        }));
        snapshot_of(&mut inner)
    };
    shared.open(Path::new("/projects/settings-b")).unwrap();
    let mut inner = shared.lock();
    let starting = snapshot_of(&mut inner);
    assert_ne!(starting.engine_id, original.engine_id);
    let mut published = Published::default();
    published.advance(original.clone()).unwrap();
    let patch = published.advance(starting).unwrap().patch.unwrap();
    assert_eq!(patch["settingsPage"], json!(null));
    assert!(patch.contains_key("engineId"));

    // Both parked projects keep their own page; resuming one never uses the other's revision.
    inner.sessions.tabs_mut().active_mut().model.settings_view = Some(Arc::new(SettingsView {
        saved_revision: 1,
        tabs: vec!["B".into()],
        settings: vec![],
    }));
    assert_eq!(snapshot_of(&mut inner).settings_page.unwrap().tabs, ["B"]);
    drop(inner);
    shared.open(Path::new("/projects/settings-a")).unwrap();
    let mut inner = shared.lock();
    let restored = snapshot_of(&mut inner);
    assert_eq!(restored.engine_id, original.engine_id);
    assert!(Arc::ptr_eq(
        restored.settings_page.as_ref().unwrap(),
        original.settings_page.as_ref().unwrap()
    ));
    for recovering in [false, true] {
        let tab = inner.sessions.tabs_mut().active_mut();
        tab.opening = (!recovering).then(|| ("other".into(), None));
        tab.model.recovering = recovering;
        let hidden = snapshot_of(&mut inner);
        let mut published = Published::default();
        published.advance(restored.clone()).unwrap();
        let patch = published.advance(hidden).unwrap().patch.unwrap();
        assert_eq!(patch["historyLoading"], true);
        assert_eq!(patch["settingsPage"], json!(null));
    }
}

#[cfg(unix)]
pub(super) mod workers {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    pub(in crate::app) fn fixture_engine(dir: &Path) -> PathBuf {
        let program = dir.join("dial");
        fs::write(&program, r#"#!/bin/sh
case "$*" in *--help*) exit 0;; esac
printf '%s\n' '{"event":"ready","session_id":"s1","model":"fixture","supported_protocol_versions":[1],"methods":["send","set_setting","get_settings","apply_settings","resume","state","list_models","list_sessions","abort","approve","set_approval","question_presented","question_answer","retry","compact","live_identity","live_stop","shutdown"]}'
n=0
while IFS= read -r line; do
  n=$((n+1))
  case "$line" in
    *'"method":"send"'*) printf '%s\n' "$line" >> prompt-requests; result='{"outcome":"completed"}' ;;
    *'"method":"set_setting"'*) result='{"saved":true}' ;;
    *'"method":"get_settings"'*) result='{"settings":[]}' ;;
    *'"method":"apply_settings"'*) touch applied; result='{}' ;;
    *'"method":"list_models"'*) result='{"models":[]}' ;;
    *'"method":"list_sessions"'*) result='{"sessions":[]}' ;;
    *'"method":"state"'*) result='{}' ;;
    *'"method":"live_identity"'*) printf '%s\n' "$line" >> identity-requests; result='{"updated":true}' ;;
    *'"method":"live_stop"'*) result='{"live":false,"stopped":true,"capture_released":true}' ;;
    *'"method":"question_presented"'*)
      printf '%s\n' "$line" >> presentation-requests
      if [ -f delay-presentation ]; then
        touch presentation-pending
        while [ ! -f release-presentation ]; do sleep 0.01; done
      fi
      if [ -f refuse-presentation ]; then
        printf '{"id":%s,"error":{"code":"not_pending","message":"fixture refused presentation"}}\n' "$n"
        continue
      fi
      result='{"presented":true}' ;;
    *'"method":"question_answer"'*) printf '%s\n' "$line" >> answer-requests; result='{"accepted":true}' ;;
    *'"method":"abort"'*|*'"method":"approve"'*|*'"method":"set_approval"'*)
      if [ -f delay-control ]; then
        touch control-pending
        while [ ! -f release-control ]; do sleep 0.01; done
      fi
      if [ -f refuse-control ]; then
        printf '{"id":%s,"error":{"code":"busy","message":"fixture refused control"}}\n' "$n"
        continue
      fi
      printf '%s\n' "$line" >> control-requests
      result='{"accepted":true}' ;;
    *'"method":"retry"'*)
      if [ -f refuse-retry ]; then
        printf '{"id":%s,"error":{"code":"invalid_params","message":"fixture refused retry"}}\n' "$n"
        continue
      fi
      result='{"outcome":"completed"}' ;;
    *'"method":"compact"'*)
      printf '%s\n' "$line" > compact-pending.tmp && mv compact-pending.tmp compact-pending
      while [ ! -f release-compact ]; do sleep 0.01; done
      result='{"compacted":false,"context_reset":true}' ;;
    *'"method":"resume"'*)
      case "$line" in
        *'"session_id":"s2"'*)
          if [ ! -f resume-refused ]; then
            touch resume-refused
            printf '{"id":%s,"error":{"code":"busy","message":"fixture busy"}}\n' "$n"
            continue
          fi
          printf '%s\n' '{"event":"active_session","session_id":"s2"}'
          result='{"session_id":"s2"}' ;;
        *)
          printf '%s\n' '{"event":"active_session","session_id":"s1"}'
          result='{"session_id":"s1"}' ;;
      esac ;;
    *'"method":"shutdown"'*) printf '{"id":%s,"result":{}}\n' "$n"; exit 0 ;;
    *) exit 1 ;;
  esac
  printf '{"id":%s,"result":%s}\n' "$n" "$result"
done
"#).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        program
    }

    #[test]
    fn control_replies_are_correlated_and_never_retargeted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let program = fixture_engine(dir.path());
        fs::create_dir(&root).unwrap();
        let shared = project_tests::test_shared(Source::Engine {
            program: program.clone(),
            origin: launcher::EngineOrigin::Flag,
            args: vec![],
        });
        *shared.selected.lock().unwrap() = Some(SelectedEngine {
            program,
            browser_warning: None,
        });
        let (wake, events) = mpsc::channel();
        *shared.wake.lock().unwrap() = wake;
        shared.open(&root).unwrap();
        let root_str = root.to_str().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let scope = loop {
            let mut inner = shared.lock();
            let (_, closed, _, _) = shared.drain_sessions(&mut inner, None, None, None, &|_| {});
            let scope = scope_for_active(&inner);
            drop(inner);
            drop(closed);
            if scope.session_id.as_deref() == Some("s1") {
                break scope;
            }
            events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("control worker stalled");
        };

        let commands = || {
            [
                Command::Abort,
                Command::Approve {
                    approval_id: "a1".into(),
                    decision: engine::parse_decision("allow").unwrap(),
                },
                Command::SetApproval("ask".into()),
            ]
        };
        for refused in [false, true] {
            if refused {
                fs::write(root.join("refuse-control"), "").unwrap();
            }
            for command in commands() {
                let reply = submit_control(&shared, root_str, &scope, command).unwrap();
                let outcome = tauri::async_runtime::block_on(control_reply(reply));
                if refused {
                    assert!(outcome.unwrap_err().contains("fixture refused control"));
                } else {
                    assert_eq!(outcome, Ok(()));
                }
            }
        }

        fs::write(root.join("delay-control"), "").unwrap();
        let pending = submit_control(&shared, root_str, &scope, Command::Abort).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !root.join("control-pending").exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let started = root.join("control-pending").exists();
        // Keep the original process alive long enough to deliver its delayed reply.
        let old = {
            let mut model = Model::starting();
            model.conversation.load_history(Some("s1"), &[]);
            std::mem::replace(
                shared.lock().sessions.tabs_mut().active_mut(),
                Tab::new(model, None),
            )
        };
        fs::write(root.join("release-control"), "").unwrap();
        assert!(started, "the fixture never received Stop");
        assert_eq!(
            submit_control(&shared, root_str, &scope, Command::Abort).unwrap_err(),
            crate::tabs::SCOPE_CHANGED
        );
        assert!(
            tauri::async_runtime::block_on(control_reply(pending))
                .unwrap_err()
                .contains("fixture refused control")
        );
        drop(old);
    }

    #[test]
    fn busy_resume_retries_in_the_origin_project_after_switching() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin");
        let selected = dir.path().join("selected");
        for root in [&origin, &selected] {
            fs::create_dir(root).unwrap();
        }
        let program = fixture_engine(dir.path());
        let shared = project_tests::test_shared(Source::Engine {
            program: program.clone(),
            origin: launcher::EngineOrigin::Flag,
            args: vec![],
        });
        *shared.selected.lock().unwrap() = Some(SelectedEngine {
            program,
            browser_warning: None,
        });
        let (wake, events) = mpsc::channel();
        *shared.wake.lock().unwrap() = wake;
        shared.open(&origin).unwrap();
        let original_worker = {
            let mut inner = shared.lock();
            let tab = inner.sessions.tabs_mut().active_mut();
            tab.enqueue(Command::Resume("s2".into())).unwrap();
            tab.id
        };
        // Switch before any response is reduced, even if the worker has already answered.
        shared.open(&selected).unwrap();
        let selected_worker = shared.lock().sessions.tabs().active().id;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (messages, closed, done) = {
                let mut inner = shared.lock();
                let (messages, closed, _, _) =
                    shared.drain_sessions(&mut inner, None, None, None, &|_| {});
                assert_eq!(inner.sessions.root(), selected.to_str());
                assert_eq!(inner.sessions.tabs().active().id, selected_worker);
                let tab = inner
                    .sessions
                    .project_mut(origin.to_str().unwrap())
                    .unwrap()
                    .active();
                let done = tab.session() == Some("s2") && !tab.opening_session();
                if done {
                    assert_ne!(tab.id, original_worker);
                }
                (messages, closed, done)
            };
            drop(closed);
            assert!(
                messages.is_empty(),
                "resume failed instead of retrying in its own project: {messages:?}"
            );
            if done {
                break;
            }
            events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("parked resume stalled");
            assert!(Instant::now() < deadline, "parked resume timed out");
        }
        assert!(origin.join("resume-refused").exists());
        assert!(!selected.join("resume-refused").exists());
    }

    #[test]
    fn live_identity_update_targets_the_owning_project_and_keeps_companion_workflow() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin");
        let other = dir.path().join("other");
        for root in [&origin, &other] {
            fs::create_dir(root).unwrap();
        }
        let program = fixture_engine(dir.path());
        let shared = project_tests::test_shared(Source::Engine {
            program: program.clone(),
            origin: launcher::EngineOrigin::Flag,
            args: vec![],
        });
        *shared.selected.lock().unwrap() = Some(SelectedEngine {
            program,
            browser_warning: None,
        });
        let (wake, events) = mpsc::channel();
        *shared.wake.lock().unwrap() = wake;
        shared.open(&origin).unwrap();
        shared.open(&other).unwrap();
        let root = origin.to_str().unwrap();
        let store = crate::identities::Store::new(Some(dir.path().join("identities")));
        let id = store.create("Orion", None, None, None).unwrap().def.id;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut inner = shared.lock();
            let (_, closed, _, _) = shared.drain_sessions(&mut inner, None, None, None, &|_| {});
            let tab = inner.sessions.project_mut(root).unwrap().active_mut();
            if tab.session() == Some("s1") {
                assert!(tab.model.live_identity_supported);
                assert!(tab.model.voice.start(None).is_some());
                break;
            }
            drop(inner);
            drop(closed);
            events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
        let update = |id| {
            let mut inner = shared.lock();
            store.select(root, "s1", id, false).unwrap();
            assert!(
                sync_live_identity(&mut inner, &store, root, "wrong-session")
                    .unwrap()
                    .is_none()
            );
            sync_live_identity(&mut inner, &store, root, "s1")
                .unwrap()
                .unwrap()
        };
        let confirm = |reply: engine::RpcReply| {
            assert_eq!(
                reply.recv_timeout(Duration::from_secs(5)).unwrap().unwrap()["updated"],
                true
            );
        };
        confirm(update(Some(id.clone())));
        confirm(update(None));
        {
            let mut inner = shared.lock();
            inner.collab_chats.entry(root.into()).or_default().session = Some("s1".into());
        }
        confirm(update(Some(id)));
        confirm(update(None));
        let requests = fs::read_to_string(origin.join("identity-requests")).unwrap();
        let contexts: Vec<_> = requests.lines().map(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["params"]["identity_context"].clone()
        }).collect();
        assert_eq!(contexts.len(), 4);
        assert_eq!(contexts[0]["name"], "Orion");
        assert!(contexts[1].is_null());
        assert_eq!(contexts[2]["name"], "Orion");
        assert!(
            contexts[2]["agents_md"]
                .as_str()
                .unwrap()
                .contains(dial_desktop_companion::mind::PROTOCOL)
        );
        assert_eq!(contexts[3]["name"], "Companion");
        assert!(!other.join("identity-requests").exists());
    }

    #[test]
    fn session_pump_drains_selected_and_parked_workers_and_defers_collab_during_restart() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("parked");
        let b = dir.path().join("selected");
        for root in [&a, &b] {
            fs::create_dir(root).unwrap();
        }
        let program = fixture_engine(dir.path());
        let shared = project_tests::test_shared(Source::Engine {
            program: program.clone(),
            origin: launcher::EngineOrigin::Flag,
            args: vec![],
        });
        *shared.selected.lock().unwrap() = Some(SelectedEngine {
            program,
            browser_warning: None,
        });
        let (wake, events) = mpsc::channel();
        *shared.wake.lock().unwrap() = wake;
        let tick = || {
            let (_, closed, _, reply) =
                shared.drain_sessions(&mut shared.lock(), None, None, None, &|_| {});
            drop(closed);
            reply
        };
        let until = |ready: &mut dyn FnMut() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                tick();
                if ready() {
                    break;
                }
                events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("session pump stalled");
                assert!(Instant::now() < deadline, "session pump timed out");
            }
        };
        shared.open(&a).unwrap();
        shared.open(&b).unwrap();
        let (a_root, b_root) = (a.to_str().unwrap(), b.to_str().unwrap());
        let scope = |root| {
            let mut inner = shared.lock();
            let tab = inner.sessions.project_mut(root).unwrap().active();
            tab.session().map(|session| SessionScope {
                session_id: Some(session.to_owned()),
                engine_id: Some(tab.id),
            })
        };
        until(&mut || scope(a_root).is_some() && scope(b_root).is_some());

        // Submit real worker requests, then make the other project visible before draining.
        let write = |root| {
            let mut inner = shared.lock();
            check_settings_destination(&inner, root, &scope_for_active(&inner)).unwrap();
            inner
                .sessions
                .tabs_mut()
                .active_mut()
                .write_settings(
                    engine::SettingsWrite::Set {
                        key: "test".into(),
                        value: json!(1),
                        linked: Default::default(),
                    },
                    engine::SettingScope::Project,
                )
                .unwrap()
        };
        shared.open(&a).unwrap();
        let a_write = write(a_root);
        shared.open(&b).unwrap();
        let b_write = write(b_root);
        assert_eq!(setting_write_reply(a_write).unwrap(), json!({"saved":true}));
        assert_eq!(setting_write_reply(b_write).unwrap(), json!({"saved":true}));
        until(&mut || {
            a.join("applied").exists()
                && b.join("applied").exists()
                && shared.lock().sessions.active_session_count() == 0
        });

        shared.open(&a).unwrap();
        let a_reply = shared
            .reconnect(Some((a_root, &scope(a_root).unwrap())))
            .unwrap()
            .unwrap();
        shared.open(&b).unwrap();
        let b_reply = shared
            .reconnect(Some((b_root, &scope(b_root).unwrap())))
            .unwrap()
            .unwrap();
        assert_eq!(
            shared.lock().sessions.reserve_restart(vec![], &[]).unwrap(),
            RestartDecision::Busy
        );
        let mut replies = vec![a_reply, b_reply];
        until(&mut || {
            replies.retain(|reply| match reply.try_recv() {
                Ok(result) => {
                    result.unwrap();
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(error) => panic!("lost reconnect acknowledgement: {error}"),
            });
            replies.is_empty()
        });

        // A queued research task does not count as a running session yet. Neither project may
        // launch it during the reservation; releasing must allow both to make progress again.
        {
            let mut inner = shared.lock();
            for root in [a_root, b_root] {
                inner
                    .collab_chats
                    .get_mut(root)
                    .unwrap()
                    .queue_test_research(Path::new(root).join("collab.json"));
            }
            let tab = inner.sessions.tabs_mut().active_mut();
            tab.model.conversation.load_history(
                Some("s1"),
                &[json!({"role":"assistant", "content":"Finished before restart."})],
            );
            inner.collab_chats.get_mut(b_root).unwrap().session = Some("s1".into());
            assert_eq!(
                inner.sessions.reserve_restart(vec![], &[]).unwrap(),
                RestartDecision::Reserved
            );
        }
        let (root, update) =
            tick().expect("a completed Companion reply must be delivered during restart");
        assert_eq!(root, b_root);
        assert_eq!(update.reply.as_deref(), Some("Finished before restart."));
        assert!(tick().and_then(|(_, update)| update.reply).is_none());
        let tab_counts = || {
            let mut inner = shared.lock();
            [a_root, b_root]
                .map(|root| inner.sessions.project_mut(root).unwrap().iter_mut().count())
        };
        assert_eq!(tab_counts(), [1, 1]);
        shared.lock().sessions.release_restart();
        tick();
        assert_eq!(tab_counts(), [2, 2]);
    }

    #[test]
    fn retry_settles_and_a_parked_compaction_keeps_its_worker_until_reply() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("origin");
        let other = dir.path().join("other");
        for path in [&root, &other] {
            fs::create_dir(path).unwrap();
        }
        let program = fixture_engine(dir.path());
        let shared = project_tests::test_shared(Source::Engine {
            program: program.clone(),
            origin: launcher::EngineOrigin::Flag,
            args: vec![],
        });
        *shared.selected.lock().unwrap() = Some(SelectedEngine {
            program,
            browser_warning: None,
        });
        let (wake, events) = mpsc::channel();
        *shared.wake.lock().unwrap() = wake;
        shared.open(&root).unwrap();
        let root_str = root.to_str().unwrap();
        let until = |ready: &mut dyn FnMut(&mut Inner) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let mut inner = shared.lock();
                let (_, closed, _, _) =
                    shared.drain_sessions(&mut inner, None, None, None, &|_| {});
                let done = ready(&mut inner);
                drop(inner);
                drop(closed);
                if done {
                    break;
                }
                events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("session pump stalled");
            }
        };
        until(&mut |inner| inner.sessions.tabs().active().model.can_send());
        let worker = {
            let mut inner = shared.lock();
            let tab = inner.sessions.tabs_mut().active_mut();
            tab.model.conversation.load_history(
                Some("s1"),
                &[json!({"role":"user", "content":"Retry this"})],
            );
            tab.id
        };
        for refused in [false, true] {
            if refused {
                fs::write(root.join("refuse-retry"), "").unwrap();
            }
            let reply = {
                let mut inner = shared.lock();
                let tab = inner.sessions.tabs_mut().active_mut();
                let reply = tab.submit_prompt(tab.model.retry().unwrap()).unwrap();
                assert!(tab.protects_work());
                assert!(tab.submit_prompt(tab.model.retry().unwrap()).is_err());
                reply
            };
            let result = tauri::async_runtime::block_on(control_reply(reply));
            if refused {
                assert!(result.unwrap_err().contains("fixture refused retry"));
            } else {
                assert_eq!(result, Ok(()));
            }
            until(&mut |inner| !inner.sessions.tabs().active().protects_work());
        }

        let reply = {
            let mut inner = shared.lock();
            let tab = inner.sessions.tabs_mut().active_mut();
            tab.submit_compact(Some("handoff".into()), Some("Keep decisions".into()))
                .unwrap()
        };
        shared.open(&other).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !root.join("compact-pending").exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let pending = fs::read_to_string(root.join("compact-pending"));
        let (selected, parked, running) = {
            let mut inner = shared.lock();
            let (_, closed, _, _) = shared.drain_sessions(&mut inner, None, None, None, &|_| {});
            drop(inner);
            drop(closed);
            let mut inner = shared.lock();
            let selected = inner.sessions.tabs().active().id;
            let parked = inner.sessions.project_mut(root_str).unwrap().active();
            (selected, parked.id, parked.protects_work())
        };
        fs::write(root.join("release-compact"), "").unwrap();
        assert_eq!(parked, worker);
        assert_ne!(selected, worker);
        assert!(running);
        let sent: serde_json::Value =
            serde_json::from_str(&pending.expect("compact did not reach the original worker"))
                .unwrap();
        assert_eq!(
            sent["params"],
            json!({"method":"handoff", "instructions":"Keep decisions", "require_method":true, "reason":"manual"})
        );
        let result =
            tauri::async_runtime::block_on(rpc_reply(reply, Some(Duration::from_secs(5)))).unwrap();
        assert_eq!(result, json!({"compacted":false, "context_reset":true}));
        until(&mut |inner| {
            !inner
                .sessions
                .project_mut(root_str)
                .unwrap()
                .active()
                .protects_work()
        });
        assert_eq!(shared.lock().sessions.tabs().active().id, selected);
    }

    fn scope_for_active(inner: &Inner) -> SessionScope {
        let tab = inner.sessions.tabs().active();
        SessionScope {
            session_id: tab.session().map(str::to_owned),
            engine_id: Some(tab.id),
        }
    }
}

#[test]
fn live_prompt_requires_current_worker_capture_permission_and_guide_support() {
    let home = tempfile::tempdir().unwrap();
    let mut shared = project_tests::test_shared(Source::Preview(Preview::Empty));
    shared.home = Some(home.path().to_string_lossy().into_owned());
    let root = "/projects/live-test";
    shared.open(Path::new(root)).unwrap();
    let mut model = Model::starting();
    model.conversation.load_history(Some("chat"), &[]);
    let mut inner = shared.lock();
    *inner.sessions.tabs_mut().active_mut() = Tab::new(model, None);
    let mut scope = SessionScope {
        session_id: Some("chat".into()),
        engine_id: Some(inner.sessions.tabs().active().id),
    };
    live::prompt_tab(&shared, &inner, root, &scope, false).unwrap();
    assert!(live::prompt_tab(&shared, &inner, root, &scope, true).is_err());
    inner
        .sessions
        .tabs_mut()
        .active_mut()
        .model
        .send_no_tools_supported = true;
    live::prompt_tab(&shared, &inner, root, &scope, true).unwrap();
    let marker = privacy::marker(&shared).unwrap();
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, []).unwrap();
    assert!(live::prompt_tab(&shared, &inner, root, &scope, false).is_err());
    std::fs::remove_file(marker).unwrap();
    scope.engine_id = Some(scope.engine_id.unwrap() + 1);
    assert!(live::prompt_tab(&shared, &inner, root, &scope, false).is_err());
}
