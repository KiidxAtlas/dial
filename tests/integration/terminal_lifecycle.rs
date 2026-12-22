//! Actual-binary Unix terminal teardown with an app-owned relay, without model inference.
//! Port rebinding establishes listener closure, not independent proof of child reaping.
#![cfg(unix)]

mod expert_help;
mod loop_mode;
mod onboarding;
mod weights_improve;

use anyhow::{Context, Result, ensure};
use dial::platform::{process, terminal};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::TcpListener,
    os::fd::AsRawFd,
    process::{Child, Command},
    time::{Duration, Instant},
};

const QUERY: &[u8] = b"\x1b[?u\x1b[c";
const PUSH: &[u8] = b"\x1b[>7u";
const POP: &[u8] = b"\x1b[<1u";
const PASTE_ON: &[u8] = b"\x1b[?2004h";
const PASTE_OFF: &[u8] = b"\x1b[?2004l";

struct Session {
    child: Child,
    child_reaped: bool,
    master: File,
    slave: File,
    original: libc::termios,
    output: Vec<u8>,
    answered: usize,
    // Keep all private state alive until after process cleanup.
    _root: tempfile::TempDir,
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.child_reaped {
            return;
        }
        // Kill before reaping so the leader's identity cannot be recycled while cleaning up
        // descendants. All behavioral assertions run before this fallback, including on error.
        let _ = process::kill_group(self.child.id());
        // On Darwin the session leader can wait for pending terminal output on exit.
        let deadline = Instant::now() + Duration::from_secs(2);
        while matches!(process::exited(&self.child), Ok(false)) && Instant::now() < deadline {
            let _ = self.drain(deadline);
            let _ = poll(&self.master, libc::POLLIN, deadline);
        }
        let _ = self.child.try_wait();
    }
}

fn termios(file: &File) -> io::Result<libc::termios> {
    let mut value = std::mem::MaybeUninit::uninit();
    // SAFETY: file owns a live terminal descriptor and value is a writable termios buffer.
    if unsafe { libc::tcgetattr(file.as_raw_fd(), value.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful tcgetattr initialized value.
    Ok(unsafe { value.assume_init() })
}

fn same_termios(original: &libc::termios, restored: &libc::termios) -> Result<()> {
    ensure!(original.c_iflag == restored.c_iflag, "c_iflag not restored");
    ensure!(original.c_oflag == restored.c_oflag, "c_oflag not restored");
    ensure!(original.c_cflag == restored.c_cflag, "c_cflag not restored");
    ensure!(
        original.c_lflag == restored.c_lflag,
        "c_lflag not restored: original={:#x}, restored={:#x}",
        original.c_lflag,
        restored.c_lflag
    );
    ensure!(original.c_cc == restored.c_cc, "c_cc not restored");
    // SAFETY: callers pass termios snapshots initialized by successful tcgetattr calls.
    let speeds_match = unsafe {
        libc::cfgetispeed(original) == libc::cfgetispeed(restored)
            && libc::cfgetospeed(original) == libc::cfgetospeed(restored)
    };
    ensure!(speeds_match, "terminal speeds not restored");
    Ok(())
}

fn poll(file: &File, events: libc::c_short, deadline: Instant) -> io::Result<()> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "PTY deadline elapsed",
            ));
        }
        let mut fd = libc::pollfd {
            fd: file.as_raw_fd(),
            events,
            revents: 0,
        };
        // Bound each event wait so exit can also be observed when no terminal bytes arrive.
        let millis = remaining.as_millis().clamp(1, 50) as libc::c_int;
        // SAFETY: one valid writable pollfd, with a bounded nonnegative timeout.
        let result = unsafe { libc::poll(&mut fd, 1, millis) };
        if result >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn occurrences(bytes: &[u8], needle: &[u8]) -> usize {
    bytes.windows(needle.len()).filter(|w| *w == needle).count()
}

fn wait_for_pty_screen(
    terminal: &mut Session,
    label: &str,
    matches: impl Fn(&str) -> bool,
) -> Result<()> {
    let render = |output: &[u8]| {
        let mut parser = vt100::Parser::new(
            std::num::NonZeroU16::new(32).unwrap(),
            std::num::NonZeroU16::new(140).unwrap(),
            0,
        );
        parser.process(output);
        parser.screen().contents()
    };
    terminal
        .until(label, |output| matches(&render(output)))
        .with_context(|| format!("screen while {label}:\n{}", render(&terminal.output)))
}

/// Answers Dial's llama.cpp capability probe (`GET /props`), which is local-server detection and not
/// inference, and returns the request line of every other request the backend received.
fn unexpected_backend_requests(backend: &TcpListener) -> Vec<String> {
    let mut unexpected = Vec::new();
    loop {
        let mut stream = match backend.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(e) => {
                unexpected.push(format!("accept failed: {e}"));
                break;
            }
        };
        // Accepted sockets may inherit the listener's nonblocking mode; read them blocking.
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut head = Vec::new();
        let mut buffer = [0; 1024];
        while !head.windows(4).any(|window| window == b"\r\n\r\n") && head.len() < 8192 {
            match stream.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => head.extend_from_slice(&buffer[..n]),
            }
        }
        let line = String::from_utf8_lossy(&head)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        if line == "GET /props HTTP/1.1" {
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        } else {
            unexpected.push(line);
        }
    }
    unexpected
}

enum FixtureAuthority {
    Private,
    Saved,
}

impl Session {
    fn start(endpoint: &str) -> Result<Self> {
        Self::start_with_authority(
            std::path::Path::new(env!("CARGO_BIN_EXE_dial")),
            endpoint,
            FixtureAuthority::Private,
            "",
            &[],
            |_, _| Ok(()),
        )
    }

    fn start_with_authority(
        program: &std::path::Path,
        endpoint: &str,
        authority: FixtureAuthority,
        extra_config: &str,
        integrations: &[&str],
        customize: impl FnOnce(&std::path::Path, &mut Command) -> Result<()>,
    ) -> Result<Self> {
        let root = tempfile::tempdir()?;
        for name in ["home", "private", "project", "tmp", "cache", "config"] {
            std::fs::create_dir(root.path().join(name))?;
        }
        std::fs::write(
            root.path().join("private/config.toml"),
            format!(
                "approval = \"ask\"\nintegrations = {integrations:?}\n[improve]\nenabled = false\n[memory]\nenabled = false\n[stats]\nenabled = false\n[sandbox]\nmode = \"off\"\nallow_network = false\n{extra_config}"
            ),
        )?;
        let (child, master, slave, original) =
            Self::launch_binary(program, root.path(), endpoint, authority, |command| {
                customize(root.path(), command)
            })?;
        Ok(Self {
            child,
            child_reaped: false,
            master,
            slave,
            original,
            output: Vec::new(),
            answered: 0,
            _root: root,
        })
    }

    fn launch_binary(
        program: &std::path::Path,
        root: &std::path::Path,
        endpoint: &str,
        authority: FixtureAuthority,
        customize: impl FnOnce(&mut Command) -> Result<()>,
    ) -> Result<(Child, File, File, libc::termios)> {
        let (master, slave) = terminal::open(32, 140)?;
        let original = termios(&slave)?;
        same_termios(&original, &termios(&master)?)
            .context("PTY master must mirror the slave's terminal attributes")?;
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", root.join("home"))
            .env("DIAL_HOME", root.join("private"))
            .env("TMPDIR", root.join("tmp"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("TERM", "xterm-256color")
            .env("PATH", "/usr/bin:/bin")
            .current_dir(root.join("project"))
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave.try_clone()?);
        match authority {
            FixtureAuthority::Saved => {}
            FixtureAuthority::Private => {
                command.args(["--model", "scripted", "--endpoint", endpoint]);
            }
        }
        customize(&mut command)?;
        terminal::controlling_child(&mut command);
        let child = process::spawn(&mut command)?;
        Ok((child, master, slave, original))
    }

    fn write(&mut self, mut bytes: &[u8], deadline: Instant) -> Result<()> {
        while !bytes.is_empty() {
            match self.master.write(bytes) {
                Ok(0) => anyhow::bail!("PTY write returned zero"),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    poll(&self.master, libc::POLLOUT, deadline)?;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
            ensure!(Instant::now() < deadline, "PTY write timed out");
        }
        Ok(())
    }

    fn drain(&mut self, deadline: Instant) -> Result<()> {
        let mut buffer = [0; 8192];
        loop {
            match self.master.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => self.output.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
            ensure!(
                self.output.len() < 4 * 1024 * 1024,
                "unbounded terminal output"
            );
            ensure!(Instant::now() < deadline, "terminal output did not quiesce");
        }
        // Reply to each complete crossterm inquiry, including inquiries split across reads.
        // The DA response is needed as well as the keyboard-flags response.
        let inquiries = occurrences(&self.output, QUERY);
        while self.answered < inquiries {
            self.write(b"\x1b[?0u\x1b[?1;2c", deadline)?;
            self.answered += 1;
        }
        Ok(())
    }

    fn until(&mut self, label: &str, predicate: impl Fn(&[u8]) -> bool) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            self.drain(deadline)?;
            if predicate(&self.output) {
                return Ok(());
            }
            ensure!(!process::exited(&self.child)?, "Dial exited before {label}");
            poll(&self.master, libc::POLLIN, deadline)
                .with_context(|| format!("waiting for {label}"))?;
        }
    }

    fn reap_with_pty_drain(&mut self, label: &str, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            self.drain(deadline)?;
            // An exit notification is not enough: on Darwin the PTY session leader can
            // still be waiting for pending terminal output before it becomes reapable.
            if self.child.try_wait()?.is_some() {
                self.child_reaped = true;
                return self.drain(deadline);
            }
            poll(&self.master, libc::POLLIN, deadline)
                .with_context(|| format!("waiting for {label} to exit"))?;
        }
    }

    fn check(&mut self, signal: libc::c_int) -> Result<()> {
        self.until("keyboard push and paste enable", |bytes| {
            occurrences(bytes, PUSH) > 0 && occurrences(bytes, PASTE_ON) > 0
        })?;
        ensure!(self.answered > 0, "keyboard inquiry was not negotiated");
        let active = termios(&self.slave)?;
        ensure!(
            active.c_lflag & libc::ICANON == 0,
            "Dial did not enter raw mode"
        );

        // Reserve a unique loopback address until just before the app binds. The app's actual
        // readiness notice (not a TCP probe) establishes ownership despite this small bind gap.
        let reservation = TcpListener::bind("127.0.0.1:0")?;
        let address = reservation.local_addr()?;
        drop(reservation);
        self.write(
            format!("/relay start {address}\r").as_bytes(),
            Instant::now() + Duration::from_secs(5),
        )?;
        let ready = format!("Listening on {address}.");
        self.until("relay Listening readiness", |bytes| {
            occurrences(bytes, ready.as_bytes()) > 0
        })?;
        ensure!(
            TcpListener::bind(address).is_err(),
            "announced relay listener was not present"
        );

        // Signal only Dial, never the process group: otherwise a broken relay cleanup is hidden.
        // SAFETY: the unreaped owned child retains this PID; signal is one of the table entries.
        ensure!(unsafe { libc::kill(self.child.id() as libc::pid_t, signal) } == 0);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.drain(deadline)?;
            if process::exited(&self.child)? {
                self.drain(deadline)?;
                break;
            }
            poll(&self.master, libc::POLLIN, deadline).context("waiting for Dial exit")?;
        }

        // None of these checks may be satisfied by the Drop fallback's group kill.
        // Darwin revokes existing slave descriptors when the controlling-session leader exits.
        // The master still exposes the same terminal attributes (validated before spawning),
        // including unrestored raw-mode bits; reading it does not repair terminal state.
        let restored = termios(&self.master).context("reading restored termios via PTY master")?;
        let terminal_result = same_termios(&self.original, &restored);
        for (enable, disable, label) in [
            (PUSH, POP, "keyboard flags"),
            (PASTE_ON, PASTE_OFF, "paste"),
        ] {
            let mut balance = 0;
            for index in 0..self.output.len() {
                if self.output[index..].starts_with(enable) {
                    balance += 1;
                }
                if self.output[index..].starts_with(disable) {
                    balance -= 1;
                    ensure!(balance >= 0, "{label} disable preceded enable");
                }
            }
            ensure!(balance == 0, "unbalanced {label} enable/disable: {balance}");
        }
        let relay_result = TcpListener::bind(address).context("relay listener survived Dial exit");
        terminal_result?;
        let _closed = relay_result?;
        Ok(())
    }
}

#[test]
fn termination_restores_terminal_and_stops_owned_relay() {
    let case = |name: &str, signal| {
        let mut failures = Vec::new();
        // A real local socket, but no inference server: any connection is a fixture violation.
        let backend = TcpListener::bind("127.0.0.1:0").unwrap();
        backend.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1", backend.local_addr().unwrap());
        let mut session = Session::start(&endpoint).unwrap();
        if let Err(error) = session.check(signal) {
            let tail = &session.output[session.output.len().saturating_sub(3_000)..];
            failures.push(format!(
                "{name}: {error:#}\nPTY tail: {:?}",
                String::from_utf8_lossy(tail)
            ));
        }
        let unexpected = unexpected_backend_requests(&backend);
        if !unexpected.is_empty() {
            failures.push(format!(
                "{name}: unexpected backend request(s): {unexpected:?}"
            ));
        }
        // Per-case cleanup happens only after all observations were captured above.
        drop(session);
        failures
    };
    // Each case mostly waits for its silent backend, and shares nothing with the others.
    let failures: Vec<String> = std::thread::scope(|scope| {
        [
            ("TERM", libc::SIGTERM),
            ("HUP", libc::SIGHUP),
            ("QUIT", libc::SIGQUIT),
        ]
        .map(|(name, signal)| scope.spawn(move || case(name, signal)))
        .into_iter()
        .flat_map(|case| case.join().unwrap())
        .collect()
    });
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

impl super::terminal_review::Terminal for Session {
    fn input(&mut self, bytes: &[u8]) -> Result<()> {
        self.write(bytes, Instant::now() + Duration::from_secs(10))
    }
    fn screen(&mut self, label: &str, predicate: impl Fn(&str) -> bool) -> Result<()> {
        wait_for_pty_screen(self, label, predicate)
    }
}

#[test]
fn interactive_edit_review_restore() -> Result<()> {
    use super::terminal_review;
    let provider = terminal_review::provider();
    let mut terminal = Session::start_with_authority(
        std::path::Path::new(env!("CARGO_BIN_EXE_dial")),
        &provider.url,
        FixtureAuthority::Private,
        "\n[assistance]\ncompact_tools = false\n[verification]\nenabled = false\n",
        &[],
        |_, _| Ok(()),
    )?;
    let project = terminal._root.path().join("project");
    wait_for_pty_screen(&mut terminal, "interactive startup", |s| {
        s.contains("What are we building?") || s.contains("Ask anything")
    })?;
    terminal_review::exercise(&mut terminal, &project)?;
    terminal.write(b"/exit\r", Instant::now() + Duration::from_secs(10))?;
    terminal.reap_with_pty_drain("review journey", Duration::from_secs(10))?;
    terminal_review::check_history(&project, &terminal._root.path().join("private"))
}

#[test]
fn interactive_turn_renders_approval_and_persists_denial() -> Result<()> {
    check_binary_approval(std::path::Path::new(env!("CARGO_BIN_EXE_dial")), false)
}

#[test]
#[ignore = "requires the absolute DIAL_CANDIDATE_BIN and its verified DIAL_CANDIDATE_SHA256"]
fn exact_candidate_terminal_approval() -> Result<()> {
    let supplied = std::path::PathBuf::from(
        std::env::var_os("DIAL_CANDIDATE_BIN").context("missing DIAL_CANDIDATE_BIN")?,
    );
    ensure!(supplied.is_absolute(), "candidate path must be absolute");
    let path = supplied.canonicalize()?;
    let expected = std::env::var("DIAL_CANDIDATE_SHA256")?;
    let identify = || dial::runtime::fingerprint::sha256_file(&path);
    ensure!(
        identify()? == expected,
        "candidate does not match expected SHA-256"
    );
    eprintln!(
        "Unix PTY runner {}-{}, executable SHA-256 {expected}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    check_binary_approval(&path, false)?;
    ensure!(identify()? == expected, "candidate changed during test");
    Ok(())
}

#[test]
fn interactive_ctrl_c_settles_the_run_during_approval() -> Result<()> {
    check_binary_approval(std::path::Path::new(env!("CARGO_BIN_EXE_dial")), true)
}

fn check_binary_approval(program: &std::path::Path, cancel: bool) -> Result<()> {
    use super::cli_print::{Server, call, text};
    use dial::config::paths::Layout;
    use dial::storage::session::Session as Journal;
    use serde_json::json;

    let prompt = "Try writing the fixture file.";
    let answer = "Fixture write was declined.";
    let provider = Server::new(vec![
        call(
            "write",
            json!({"path":"denied.txt","content":"must not exist"}),
        ),
        text(answer),
    ]);
    let mut terminal = Session::start_with_authority(
        program,
        &provider.url,
        FixtureAuthority::Private,
        "",
        &[],
        |_, _| Ok(()),
    )?;
    let project = terminal._root.path().join("project");
    let deadline = || Instant::now() + Duration::from_secs(10);
    terminal.until("terminal readiness", |bytes| {
        occurrences(bytes, PASTE_ON) > 0
    })?;
    terminal.write(format!("{prompt}\r").as_bytes(), deadline())?;
    terminal
        .until("approval choice", |bytes| {
            occurrences(bytes, b"Allow once") > 0
        })
        .with_context(|| {
            format!(
                "provider requests: {}; PTY tail: {:?}",
                provider.requests.lock().len(),
                String::from_utf8_lossy(
                    &terminal.output[terminal.output.len().saturating_sub(2200)..]
                )
            )
        })?;
    ensure!(
        !project.join("denied.txt").exists(),
        "write ran before approval"
    );
    ensure!(
        provider.requests.lock().len() == 1,
        "turn did not wait for approval"
    );
    let layout = Layout::with_user_dir(&project, terminal._root.path().join("private"))?;
    // Escape denies; Ctrl+C stops the run without releasing it to do another inference.
    let (key, expected): (&[u8], &str) = if cancel {
        (b"\x03", "interrupted")
    } else {
        (b"\x1b", answer)
    };
    terminal.write(key, deadline())?;
    terminal
        .until("turn output", |bytes| {
            occurrences(bytes, expected.as_bytes()) > 0
        })
        .with_context(|| {
            format!(
                "provider requests: {}; PTY tail: {:?}",
                provider.requests.lock().len(),
                String::from_utf8_lossy(
                    &terminal.output[terminal.output.len().saturating_sub(1700)..]
                )
            )
        })?;
    terminal.write(b"/exit\r", deadline())?;
    let exit_deadline = deadline();
    loop {
        terminal.drain(exit_deadline)?;
        if process::exited(&terminal.child)? {
            break;
        }
        poll(&terminal.master, libc::POLLIN, exit_deadline).context("waiting for /exit")?;
    }
    same_termios(&terminal.original, &termios(&terminal.master)?)?;
    ensure!(occurrences(&terminal.output, PASTE_OFF) > 0);
    ensure!(
        !project.join("denied.txt").exists(),
        "denied write took effect"
    );
    let requests = provider.requests.lock();
    ensure!(
        requests.len() == if cancel { 1 } else { 2 },
        "expected a follow-on inference only after Escape, not Ctrl+C"
    );
    ensure!(requests.iter().all(|request| request["stream"] == true));
    let journals = Journal::list_by_activity(&layout, 2)?;
    ensure!(
        journals.len() == 1,
        "expected exactly one persisted conversation"
    );
    let saved = Journal::read(&journals[0].path)?.messages();
    ensure!(
        saved
            .iter()
            .filter(|m| m["role"] == "user" && m["content"] == prompt)
            .count()
            == 1
    );
    ensure!(
        saved
            .iter()
            .filter(|m| m["role"] == "assistant" && m["content"] == answer)
            .count()
            == usize::from(!cancel)
    );
    if cancel {
        return Ok(());
    }
    for history in [
        requests[1]["messages"]
            .as_array()
            .context("follow-up conversation")?,
        &saved,
    ] {
        ensure!(
            history.iter().any(|m| m["role"] == "tool"
                && m["content"]
                    .as_str()
                    .is_some_and(|s| s.to_ascii_lowercase().contains("denied"))),
            "tool denial missing from conversation"
        );
    }
    Ok(())
}
