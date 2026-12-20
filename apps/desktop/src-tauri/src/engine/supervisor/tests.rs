use super::*;
use crate::engine::Update;
use crate::model::Model;

#[test]
fn reattach_preserves_pending_decisions_without_replaying_requests() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let socket = dir.path().join("rpc");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = thread::spawn(move || {
        // Refuse any duplicate handshake, prompt or automatic answer. The original
        // turn's late reply must not be mistaken for the new controller's state.
        let mut engine = Command::new("/bin/sh");
        engine.arg("-c").arg(r#"
            echo '{"event":"ready","session_id":"s","seq":1,"methods":["hello","state","send","shutdown"],"supported_protocol_versions":[2]}'
            read -r line; case $line in *hello*) ;; *) exit 1;; esac
            echo '{"id":1,"result":{"protocol_version":2}}'
            read -r line; case $line in *send*) ;; *) exit 1;; esac
            echo '{"event":"approval","seq":2,"session_id":"s","approval_id":"a","tool":"write","summary":"change"}'
            read -r line; case $line in *state*) ;; *) exit 1;; esac
            echo '{"id":2,"result":{"late":true}}'
            echo '{"id":3,"result":{"ok":true}}'
            read -r line; case $line in *shutdown*) ;; *) exit 1;; esac
            echo '{"id":4,"result":{}}'
        "#);
        supervise(listener, &mut engine).unwrap();
    });
    let connect = || attach(UnixStream::connect(&socket).unwrap());
    let mut first = connect().unwrap();
    assert!(connect().is_err());
    first.request("send", json!({})).unwrap();
    assert!(matches!(
        first.poll(SHUTDOWN),
        Some(dial_client::Message::Event(_))
    ));
    drop(first);
    let deadline = Instant::now() + SHUTDOWN;
    let mut second = loop {
        match connect() {
            Ok(client) => break client,
            Err(error) => {
                assert!(Instant::now() < deadline, "{error}");
                thread::sleep(Duration::from_millis(10));
            }
        }
    };
    let mut model = Model::starting();
    let follow = model.apply(Update::Connected(Box::new(second.ready().clone())));
    assert!(follow.contains(&super::super::Command::Recover));
    assert!(model.conversation.turn_running());
    assert_eq!(model.conversation.pending_approvals().len(), 1);
    assert_eq!(
        second.call("state", json!({}), SHUTDOWN).unwrap(),
        json!({"ok":true})
    );
    second.call("shutdown", json!({}), SHUTDOWN).unwrap();
    server.join().unwrap();
}

use crate::provider;
#[path = "../../../tests/fixtures/write_call.rs"]
mod tool_fixture;

#[test]
#[ignore = "requires DIAL_TEST_DESKTOP and DIAL_TEST_ENGINE binaries"]
fn live_session_survives_controller_exit_with_approval() {
    let desktop = PathBuf::from(std::env::var_os("DIAL_TEST_DESKTOP").unwrap());
    const CHILD: &str = "DIAL_TEST_CONTROLLER_URL";
    if let Ok(url) = std::env::var(CHILD) {
        let command = fixture_command(&url);
        let mut first = attach(open(&command, &desktop).unwrap()).unwrap();
        first.send("Deny this fixture write").unwrap();
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        loop {
            assert!(Instant::now() < deadline);
            match first.poll(SHUTDOWN) {
                Some(dial_client::Message::Event(event)) => {
                    if let Some(approval) = event.approval() {
                        fs::write("approval.id", approval.approval_id).unwrap();
                        return;
                    }
                }
                Some(_) => panic!("turn ended before approval"),
                None => (),
            }
        }
    }
    let project = tempfile::tempdir_in("/tmp").unwrap();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    fs::write(home.path().join("config.toml"), "approval = \"ask\"\nintegrations = []\n[assistance]\ncompact_tools = false\n[improve]\nenabled = false\n[verification]\nenabled = false\n").unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let provider = thread::spawn(move || {
        provider::scripted_provider(
            listener,
            [
                tool_fixture::write_call("denied", "denied.txt", "must not appear"),
                json!({"role":"assistant","content":"Denied turn finished."}),
            ],
            None,
            None,
            |_| {},
        )
    });
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "engine::supervisor::tests::live_session_survives_controller_exit_with_approval",
        ])
        .current_dir(project.path())
        .env(CHILD, &url)
        .env("DIAL_HOME", home.path())
        .status()
        .unwrap();
    assert!(status.success());
    let approval_id = fs::read_to_string(project.path().join("approval.id")).unwrap();
    let mut command = fixture_command(&url);
    command
        .current_dir(project.path())
        .env("DIAL_HOME", home.path());
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut client = loop {
        assert!(Instant::now() < deadline);
        if let Ok(client) = attach(open(&command, &desktop).unwrap()) {
            break client;
        }
        thread::sleep(Duration::from_millis(20));
    };
    let mut model = Model::starting();
    model.apply(Update::Connected(Box::new(client.ready().clone())));
    let restored = model
        .conversation
        .pending_approvals()
        .first()
        .map(|a| &a.request.approval_id);
    let running = model.conversation.turn_running();
    let denial = client.approve(&approval_id, dial_client::Decision::Deny, SHUTDOWN);
    let history = loop {
        let response = client.call("recovery_snapshot", json!({}), SHUTDOWN);
        if response.is_ok() || Instant::now() >= deadline {
            break response;
        }
        thread::sleep(Duration::from_millis(50));
    };
    client.call("shutdown", json!({}), SHUTDOWN).unwrap();
    assert!(running);
    assert_eq!(restored, Some(&approval_id));
    denial.unwrap();
    assert!(
        history.unwrap()["messages"]
            .to_string()
            .contains("Denied turn finished.")
    );
    assert!(!project.path().join("denied.txt").exists());
    provider.join().unwrap();
}

fn fixture_command(url: &str) -> Command {
    let mut launch = Launch::new(std::env::var_os("DIAL_TEST_ENGINE").unwrap())
        .current_dir(std::env::current_dir().unwrap())
        .env("NO_PROXY", "127.0.0.1")
        .env("DIAL_DEFER_SESSION", "1")
        .args(["--endpoint", url, "--model", "scripted", "--sandbox", "off"]);
    if let Some(home) = std::env::var_os("DIAL_HOME") {
        launch = launch.env("DIAL_SUBSCRIPTION_AUTH_HOME", home);
    }
    launch.command()
}

#[test]
fn ordinary_quit_revokes_lease_even_when_shutdown_is_refused() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let socket = dir.path().join("rpc");
    let listener = UnixListener::bind(&socket).unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut engine = Command::new("/bin/sh");
        engine.arg("-c").arg(r#"
            echo '{"event":"ready","session_id":"s","seq":1,"methods":["hello","shutdown"],"supported_protocol_versions":[2]}'
            read -r line
            echo '{"id":1,"result":{"protocol_version":2}}'
            read -r line
            echo '{"id":2,"error":{"code":"busy","message":"busy"}}'
            cat >/dev/null
        "#);
        tx.send(supervise(listener, &mut engine)).unwrap();
    });
    let client = attach(UnixStream::connect(&socket).unwrap()).unwrap();
    let flag = std::sync::atomic::AtomicBool::new(false);
    super::super::Mode {
        detach: Some(&flag),
        allow_legacy_private_fork: false,
    }
    .close(client);
    rx.recv_timeout(SHUTDOWN * 2).unwrap().unwrap();
}

#[test]
fn lease_expires_after_detach_even_with_engine_output() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let listener = UnixListener::bind(dir.path().join("rpc")).unwrap();
    let (controller, peer) = UnixStream::pair().unwrap();
    let (mut engine, transport) = UnixStream::pair().unwrap();
    let (tx, rx) = mpsc::channel();
    let lease = Duration::from_millis(100);
    thread::spawn(move || {
        let writer = transport.try_clone().unwrap();
        tx.send(pump(listener, peer, writer, transport, lease))
            .unwrap();
    });
    engine.set_read_timeout(Some(SHUTDOWN)).unwrap();
    let mut input = BufReader::new(engine.try_clone().unwrap());
    send(
        &mut engine,
        &json!({"event":"ready","session_id":"s","seq":1,
        "methods":["hello"],"supported_protocol_versions":[2]}),
    )
    .unwrap();
    let connect = thread::spawn(move || attach(controller).unwrap());
    let hello = read_frame(&mut input).unwrap();
    assert_eq!(hello["method"], "hello");
    send(
        &mut engine,
        &json!({"id":hello["id"],"result":{"protocol_version":2}}),
    )
    .unwrap();
    let client = connect.join().unwrap();
    assert!(matches!(
        rx.recv_timeout(lease * 2),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    let detached = Instant::now();
    drop(client);
    let result = loop {
        match rx.recv_timeout(lease / 5) {
            Ok(result) => break result,
            Err(mpsc::RecvTimeoutError::Timeout) if detached.elapsed() < SHUTDOWN => {
                let _ = send(&mut engine, &json!({"event":"ping"}));
            }
            _ => panic!("detached engine outlived its lease"),
        }
    };
    result.unwrap();
    assert!(detached.elapsed() >= lease);
}
