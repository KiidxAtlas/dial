//! Desktop's native worker with a real Engine and a deterministic loopback model.
use dial_client::{Decision, Effect, Launch, Message};
use dial_desktop::engine::{Command, Engine, RpcFailure, RpcReply, Update};
use dial_desktop::model::{Connection, Model};
use serde_json::{Value, json};
use std::{
    fs,
    net::TcpListener,
    path::Path,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(30);

#[path = "fixtures/scripted_provider.rs"]
mod provider;
#[path = "fixtures/write_call.rs"]
mod tool_fixture;
use provider::scripted_provider;
use tool_fixture::write_call;

fn await_update<T>(
    engine: &Engine,
    wake: &mpsc::Receiver<()>,
    f: impl Fn(Update) -> Option<T>,
) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        for update in engine.drain() {
            if let Update::ConnectFailed(error) = &update {
                panic!("Desktop worker could not connect: {error}");
            }
            if let Some(value) = f(update) {
                return value;
            }
        }
        wake.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("Desktop worker update timed out");
    }
}

fn connect(launch: Launch) -> (Engine, mpsc::Receiver<()>, String) {
    let (tx, rx) = mpsc::channel();
    let engine = Engine::spawn(
        launch,
        Arc::new(move || {
            let _ = tx.send(());
        }),
    );
    let session = await_update(&engine, &rx, |update| match update {
        Update::Connected(ready) => {
            assert_eq!(ready.common_version(), Some(2));
            Some(ready.session_id.clone())
        }
        _ => None,
    });
    (engine, rx, session)
}

fn reply(reply: RpcReply) -> Value {
    reply
        .recv_timeout(WAIT)
        .expect("Desktop worker reply timed out")
        .unwrap()
}

fn send(engine: &Engine, text: &str) -> RpcReply {
    engine
        .submit(Command::Send {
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
}

fn turn_result(engine: &Engine, wake: &mpsc::Receiver<()>) -> Value {
    await_update(engine, wake, |update| match update {
        Update::Message(Message::Response { method, result, .. }) if method == "send" => {
            Some(result.unwrap())
        }
        _ => None,
    })
}

fn fixture_launch(launch: Launch, project: &Path, home: &Path, endpoint: &str) -> Launch {
    launch
        .current_dir(project)
        .env("DIAL_HOME", home)
        .env("DIAL_SUBSCRIPTION_AUTH_HOME", home)
        .env("DIAL_NO_BROWSER", "1")
        .env("NO_PROXY", "127.0.0.1")
        .args([
            "--endpoint",
            endpoint,
            "--model",
            "scripted",
            "--sandbox",
            "off",
        ])
}

#[test]
#[ignore = "requires DIAL_TEST_ENGINE pointing to a real Engine executable"]
fn desktop_worker_preserves_approval_review_and_restore_across_restart() {
    let program = std::env::var_os("DIAL_TEST_ENGINE").expect("DIAL_TEST_ENGINE");
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path().join("project 日本語 with spaces");
    let home = fixture.path().join("engine home");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&home).unwrap();
    fs::write(home.join("config.toml"), "approval = \"ask\"\nintegrations = []\n[assistance]\ncompact_tools = false\n[improve]\nenabled = false\n[verification]\nenabled = false\n").unwrap();
    let path = "notes 日本語.txt";
    let file = project.join(path);
    let original = b"one\r\ntwo\r\n";
    fs::write(&file, original).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let (started, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let provider = thread::spawn(move || {
        scripted_provider(
            listener,
            [
                write_call("denied", "denied.txt", "must never be written"),
                json!({"role":"assistant","content":"Denied turn finished."}),
                json!({"role":"assistant","tool_calls":[{"index":0,"id":"read-notes","type":"function","function":{
                    "name":"read","arguments":json!({"path":path}).to_string()
                }}]}),
                write_call("allowed", path, "updated\n"),
                json!({"role":"assistant","content":"Approved turn finished."}),
            ],
            Some((started, released)),
            None,
            |_| {},
        )
    });
    let launch = || fixture_launch(Launch::new(&program), &project, &home, &endpoint);
    let (mut engine, wake, session) = connect(launch());
    for (decision, prompt, expected) in [
        (
            Decision::Deny,
            "Deny the first fixture write",
            "Denied turn finished.",
        ),
        (
            Decision::Allow,
            "Approve the second fixture write",
            "Approved turn finished.",
        ),
    ] {
        let turn = send(&engine, prompt);
        let approval = await_update(&engine, &wake, |update| match update {
            Update::Message(Message::Event(event)) => event.approval(),
            _ => None,
        });
        assert_eq!(approval.tool, "write");
        let approval_id = approval.approval_id;
        assert!(!project.join("denied.txt").exists());
        assert_eq!(fs::read(&file).unwrap(), original);
        reply(
            engine
                .submit(Command::Approve {
                    approval_id: approval_id.clone(),
                    decision,
                })
                .unwrap(),
        );
        let duplicate = engine
            .submit(Command::Approve {
                approval_id,
                decision: Decision::Allow,
            })
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap();
        assert!(
            matches!(duplicate, Err(RpcFailure::Coded { ref code, .. }) if code == "not_pending"),
            "{duplicate:?}"
        );
        assert_eq!(
            reply(turn),
            Value::Null,
            "the worker acknowledges a send when work begins"
        );
        let completed = turn_result(&engine, &wake);
        assert_eq!(completed["text"], expected, "{completed}");
        assert!(!project.join("denied.txt").exists());
    }
    let interrupted = send(&engine, "Interrupt the stalled turn");
    waiting
        .recv_timeout(WAIT)
        .expect("silent inference started");
    reply(engine.submit(Command::Abort).unwrap());
    let result = turn_result(&engine, &wake);
    assert_eq!(result["interrupted"], true, "{result}");
    assert_eq!(
        reply(interrupted),
        Value::Null,
        "a recorded prompt is acknowledged before the model answers"
    );
    release.send(()).unwrap();
    provider.join().unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"updated\n");

    let (contender, _, contender_session) = connect(launch());
    assert_ne!(session, contender_session);
    let rpc_contender = |method, params| contender.rpc(method, params).unwrap();
    let listed = reply(rpc_contender("list_sessions", json!({})));
    let owner = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["session_id"] == session)
        .expect("owner session is listed");
    assert_eq!(owner["open_elsewhere"], true, "{owner}");
    for (method, params) in [
        ("resume", json!({"session_id":session})),
        ("delete_session", json!({"session_id":session})),
    ] {
        let refused = rpc_contender(method, params).recv_timeout(WAIT).unwrap();
        assert!(
            matches!(refused, Err(RpcFailure::Coded { ref code, .. }) if code == "busy"),
            "{method}: {refused:?}"
        );
    }
    assert_eq!(
        reply(rpc_contender("state", json!({})))["session_id"],
        contender_session
    );
    engine.shutdown();

    let mut engine = contender;
    reply(engine.submit(Command::Resume(session.clone())).unwrap());
    let rpc = |method, params| reply(engine.rpc(method, params).unwrap());
    assert_eq!(rpc("state", json!({}))["session_id"], session);
    let listed = rpc("list_checkpoints", json!({}));
    let checkpoints = listed["checkpoints"].as_array().unwrap();
    assert_eq!(checkpoints.len(), 1, "{listed}");
    let turn = &checkpoints[0]["turn"];
    let diff = || {
        rpc(
            "checkpoint_diff",
            json!({"session_id":session,"turn":turn,"path":path}),
        )
    };
    let restore = |token: &Value| {
        engine
            .rpc(
                "restore_checkpoint_files",
                json!({
                    "session_id":session,"turn":turn,"files":[{"path":path,"token":token}]
                }),
            )
            .unwrap()
    };
    let before = diff();
    assert_eq!(before["safe_restore"], true, "{before}");
    let patch = before["diff"].as_str().unwrap();
    assert!(
        patch.contains("-one") && patch.contains("+updated"),
        "{patch}"
    );
    fs::write(&file, b"later local work\r\n").unwrap();
    let conflict = restore(&before["token"]).recv_timeout(WAIT).unwrap();
    assert!(
        matches!(conflict, Err(RpcFailure::Coded { ref code, .. }) if code == "conflict"),
        "{conflict:?}"
    );
    assert_eq!(fs::read(&file).unwrap(), b"later local work\r\n");
    assert_eq!(diff()["safe_restore"], false);
    fs::write(&file, b"updated\n").unwrap();
    reply(restore(&diff()["token"]));
    assert_eq!(fs::read(&file).unwrap(), original);
    let history = rpc("messages_page", json!({"offset":0,"limit":50}));
    assert!(
        history["messages"]
            .to_string()
            .contains("Approve the second fixture write"),
        "{history}"
    );
    assert!(!project.join("denied.txt").exists());
    engine.shutdown();
}

#[test]
#[ignore = "requires DIAL_TEST_ENGINE pointing to a real Engine executable and Python 3"]
fn desktop_worker_reports_a_killed_engine_and_resumes_without_replaying() {
    let program = std::env::var_os("DIAL_TEST_ENGINE").expect("DIAL_TEST_ENGINE");
    let python = std::env::var_os("DIAL_TEST_PYTHON")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path().join("project 日本語");
    let home = fixture.path().join("home");
    let marker = fixture.path().join("kill.signal");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&home).unwrap();
    fs::write(
        home.join("config.toml"),
        "integrations = []\n[verification]\nenabled = false\n",
    )
    .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let (started, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let provider = thread::spawn(move || {
        scripted_provider(
            listener,
            [json!({"role":"assistant","content":"Persisted before the crash."})],
            Some((started, released)),
            Some("Keep this conversation"),
            |_| {},
        )
    });
    // Launch adds `rpc` immediately after the program. Python runs the fixture from a file
    // named `rpc` in the temporary project and passes through the rest of the real arguments.
    fs::write(
        project.join("rpc"),
        include_bytes!("fixtures/abrupt_engine.py"),
    )
    .unwrap();
    let wrapped = Launch::new(python)
        .env("DIAL_TEST_REAL_ENGINE", &program)
        .env("DIAL_TEST_CRASH_MARKER", &marker);
    let (mut engine, wake, session) = connect(fixture_launch(wrapped, &project, &home, &endpoint));
    let first = send(&engine, "Keep this conversation");
    reply(first);
    assert_eq!(
        turn_result(&engine, &wake)["text"],
        "Persisted before the crash."
    );

    let prompt = "Do not replay this turn";
    let lost = send(&engine, prompt);
    let mut model = Model::starting();
    let requested = await_update(&engine, &wake, |update| match &update {
        Update::Requested {
            command: Command::Send { text, .. },
            id,
        } if text == prompt => Some((*id, update)),
        _ => None,
    });
    assert!(model.apply(requested.1).is_empty());
    waiting
        .recv_timeout(WAIT)
        .expect("Engine is serving the silent turn");
    fs::write(&marker, b"kill owned child").unwrap();
    let outstanding = await_update(&engine, &wake, |update| match update {
        Update::Message(Message::Disconnected { outstanding }) => Some(outstanding),
        _ => None,
    });
    assert!(
        marker.with_extension("killed").is_file(),
        "fixture did not kill the real Engine"
    );
    assert_eq!(outstanding.len(), 1, "{outstanding:?}");
    assert_eq!(outstanding[0].id, requested.0);
    assert_eq!(outstanding[0].method, "send");
    assert_eq!(outstanding[0].effect, Effect::MayHaveApplied);
    assert!(
        model
            .apply(Update::Message(Message::Disconnected { outstanding }))
            .is_empty()
    );
    assert_eq!(model.connection(), &Connection::Ended);
    assert!(!model.can_send());
    assert_eq!(
        reply(lost),
        Value::Null,
        "the prompt was recorded before the engine died"
    );
    engine.shutdown();
    assert!(engine.rpc("state", json!({})).is_err());
    release.send(()).unwrap();
    provider.join().unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let recovered = thread::spawn(move || {
        scripted_provider(
            listener,
            [json!({"role":"assistant","content":"Explicit follow-up worked."})],
            None,
            Some("Explicit follow-up"),
            |_| {},
        )
    });
    let (mut replacement, wake, _) = connect(fixture_launch(
        Launch::new(program),
        &project,
        &home,
        &endpoint,
    ));
    reply(
        replacement
            .submit(Command::Resume(session.clone()))
            .unwrap(),
    );
    assert_eq!(
        reply(replacement.rpc("state", json!({})).unwrap())["session_id"],
        session
    );
    let history = reply(
        replacement
            .rpc("messages_page", json!({"offset":0,"limit":50}))
            .unwrap(),
    );
    assert!(
        history["messages"]
            .to_string()
            .contains("Persisted before the crash."),
        "{history}"
    );
    assert!(
        history["messages"].to_string().contains(prompt),
        "an acknowledged prompt survives the crash: {history}"
    );
    reply(send(&replacement, "Explicit follow-up"));
    assert_eq!(
        turn_result(&replacement, &wake)["text"],
        "Explicit follow-up worked."
    );
    recovered.join().unwrap();
    replacement.shutdown();
}
