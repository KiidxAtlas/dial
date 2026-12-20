use super::*;
use std::sync::mpsc;

#[test]
fn detached_shell_keeps_state_and_scrollback_until_explicit_close() {
    // Use the test executable as a headless entry point. Neither side uses
    // Desktop's real runtime directory, environment or projects.
    const CHILD: &str = "DIAL_TEST_TERMINAL_HOST";
    if std::env::var_os(CHILD).is_some() {
        let root = std::env::current_dir().unwrap();
        listen(Endpoint::new(Path::new("ipc"), &root).unwrap(), &root).unwrap();
        return;
    }
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path();
    let dir = root.join("ipc");
    let endpoint = Endpoint::new(&dir, root).unwrap();
    assert_ne!(endpoint.socket, Endpoint::new(&dir, &dir).unwrap().socket);
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "terminal::host::tests::detached_shell_keeps_state_and_scrollback_until_explicit_close",
        ])
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("SHELL", "/bin/sh")
        .env("PATH", "/bin:/usr/bin")
        .env(CHILD, "1");
    let connection = endpoint.start(&mut command).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut first = Terminals::default();
    let id = first
        .attach(connection, 80, 24, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
    first.write(id, "saved=42; echo before-$saved\n").unwrap();
    wait_for(&rx, "before-42");
    assert!(first.open_ids().is_empty());
    drop(first);

    let mut refused = UnixStream::connect(&endpoint.socket).unwrap();
    refused.set_read_timeout(Some(TIMEOUT)).unwrap();
    refused.write_all(&[0; 32]).unwrap();
    assert_eq!(refused.read(&mut [0]).unwrap(), 0);
    let stream = endpoint
        .authenticate(UnixStream::connect(&endpoint.socket).unwrap())
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let mut next = Terminals::default();
    let id = next
        .attach(stream, 90, 22, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
    wait_for(&rx, "before-42");
    next.resize(id, 100, 30).unwrap();
    next.write(id, "echo after-$saved\n").unwrap();
    wait_for(&rx, "after-42");
    next.close(id);
    while let TerminalEvent::Data { .. } = rx.recv_timeout(TIMEOUT).unwrap() {}
    let until = Instant::now() + TIMEOUT;
    while endpoint.socket.exists() && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!endpoint.socket.exists());
}

fn wait_for(rx: &mpsc::Receiver<TerminalEvent>, text: &str) {
    let until = Instant::now() + TIMEOUT * 2;
    let mut output = String::new();
    while !output.contains(text) {
        let TerminalEvent::Data { data, .. } = rx
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .unwrap()
        else {
            panic!("Shell exited unexpectedly");
        };
        output.push_str(&data);
    }
}

#[test]
fn replay_is_utf8_bounded_and_cannot_query_the_emulator() {
    let mut output = Output::default();
    output.event(TerminalEvent::Data {
        id: 1,
        data: format!("old{}!\x1b[6n\u{9b}", "é".repeat(HISTORY)),
    });
    assert!(output.history.len() <= HISTORY);
    assert!(!output.history.contains(&b'o'));
    let (mut reader, writer) = UnixStream::pair().unwrap();
    let sink = thread::spawn(move || {
        let mut replay = String::new();
        reader.read_to_string(&mut replay).unwrap();
        replay
    });
    output.replay(writer).unwrap();
    drop(output);
    let replay = sink.join().unwrap();
    assert_eq!(replay, format!("{}!", "é".repeat(HISTORY / 2 - 1)));
}

#[test]
fn replay_strips_fragmented_controls_and_resumes_at_a_live_boundary() {
    let mut output = Output::default();
    let send = |output: &mut Output, data: &str| {
        output.event(TerminalEvent::Data {
            id: 1,
            data: data.into(),
        });
    };
    for ch in "\x1b[31mred\u{9b}0m\t\x1b]0;title\x07\x1b(B✓\r\n\x1bPquery\x1b\\\u{9f}hidden\u{9c}\x1b]52;c;".chars() {
        send(&mut output, &ch.to_string());
    }
    send(&mut output, &"A".repeat(HISTORY + 1));
    let (mut reader, writer) = UnixStream::pair().unwrap();
    output.replay(writer).unwrap();
    send(&mut output, "tail\x1b");
    send(&mut output, "\\\x1b[32mlive\x1b[0m");
    drop(output);
    let mut received = String::new();
    reader.read_to_string(&mut received).unwrap();
    assert_eq!(received, "red\t✓\r\n\x1b[32mlive\x1b[0m");
}
