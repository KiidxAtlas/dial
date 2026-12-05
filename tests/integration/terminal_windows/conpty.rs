use crate::cli_print::{Server, call, text};
use anyhow::{Context, Result, ensure};
use dial::{
    config::paths::Layout,
    platform::{NativePtyChild, process, spawn_conpty},
    storage::session::Session as Journal,
};
use serde_json::json;
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

const COLS: u16 = 140;
const ROWS: u16 = 32;
const WAIT: Duration = Duration::from_secs(30);

pub(super) fn qualify_candidate() -> Result<()> {
    let supplied = env::var_os("DIAL_CANDIDATE_BIN")
        .context("set DIAL_CANDIDATE_BIN to the exact Windows candidate executable")?;
    ensure!(
        Path::new(&supplied).is_absolute(),
        "DIAL_CANDIDATE_BIN must be an absolute executable path"
    );
    let path = fs::canonicalize(supplied).context("resolve DIAL_CANDIDATE_BIN")?;
    let (machine, hash) = identify(&path)?;
    let expected = env::var("DIAL_CANDIDATE_SHA256")
        .context("set DIAL_CANDIDATE_SHA256 to the verified lowercase executable digest")?;
    ensure!(
        hash == expected,
        "candidate does not match expected SHA-256"
    );
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
    let (mut emulated, mut native) = (0, 0);
    // SAFETY: the pseudohandle is valid for this process; both outputs are writable u16s.
    if unsafe { IsWow64Process2(GetCurrentProcess(), &mut emulated, &mut native) } == 0 {
        return Err(io::Error::last_os_error()).context("detect native Windows architecture");
    }
    // PE machine IDs of the shipped x64 and ARM64 targets.
    ensure!(
        emulated == 0 && matches!(native, 0x8664 | 0xaa64) && machine == native,
        "qualification requires a native x64 or Arm64 test runner and matching candidate (runner emulation={emulated:#x}, host={native:#x}, artifact={machine:#x})"
    );
    println!(
        "Windows ConPTY candidate: {} SHA-256 {hash} ({})",
        path.display(),
        env::consts::ARCH
    );
    exercise(&path)?;
    ensure!(
        identify(&path)?.1 == hash,
        "candidate changed during qualification"
    );
    Ok(())
}

fn identify(path: &Path) -> Result<(u16, String)> {
    use sha2::{Digest, Sha256};
    ensure!(
        path.is_file(),
        "candidate must be an executable file, not a directory"
    );
    let mut file = File::open(path)?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos)
        .context("read candidate DOS header")?;
    ensure!(
        &dos[..2] == b"MZ",
        "candidate must be a Windows PE executable"
    );
    file.seek(SeekFrom::Start(
        u32::from_le_bytes(dos[60..64].try_into()?) as u64
    ))?;
    let mut pe = [0; 6];
    file.read_exact(&mut pe)
        .context("read candidate PE header")?;
    ensure!(
        &pe[..4] == b"PE\0\0",
        "candidate must be a Windows PE executable"
    );
    file.rewind()?;
    let mut digest = Sha256::new();
    io::copy(&mut file, &mut digest)?;
    Ok((
        u16::from_le_bytes(pe[4..6].try_into()?),
        format!("{:x}", digest.finalize()),
    ))
}

struct Terminal {
    output: Receiver<io::Result<Vec<u8>>>,
    child: NativePtyChild,
    reader: thread::JoinHandle<()>,
    screen: vt100::Parser,
    tail: Vec<u8>,
    total: usize,
}

impl Terminal {
    fn open(
        bin: &Path,
        args: &[OsString],
        project: &Path,
        env: &[(OsString, OsString)],
    ) -> Result<Self> {
        let mut child = spawn_conpty(bin.as_os_str(), args, Some(project), env, COLS, ROWS)
            .context("launch Dial in native Windows ConPTY")?;
        let mut pipe = child.output().try_clone()?;
        let (tx, output) = mpsc::sync_channel(16);
        let reader = thread::spawn(move || {
            let mut buffer = [0; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(Ok(buffer[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::BrokenPipe => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            output,
            child,
            reader,
            screen: vt100::Parser::new(
                std::num::NonZeroU16::new(ROWS).unwrap(),
                std::num::NonZeroU16::new(COLS).unwrap(),
                0,
            ),
            tail: Vec::new(),
            total: 0,
        })
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let mut input = self.child.input().try_clone()?;
        let bytes = bytes.to_vec();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(input.write_all(&bytes));
        });
        rx.recv_timeout(WAIT)
            .context("write to ConPTY timed out")??;
        Ok(())
    }

    fn drain_one(&mut self) -> Result<()> {
        match self.output.recv_timeout(Duration::from_millis(50)) {
            Ok(bytes) => {
                let bytes = bytes.context("read ConPTY output")?;
                let previous = self.tail.len();
                self.tail.extend_from_slice(&bytes);
                // ConPTY may request a cursor position; answer each complete query once, even
                // when split across two reads. Do not send Unix Kitty negotiation sequences.
                let query = b"\x1b[6n";
                let replies = self.tail[previous.saturating_sub(query.len() - 1)..]
                    .windows(query.len())
                    .filter(|w| *w == query)
                    .count();
                let mut cursor = Vec::new();
                for _ in 0..replies {
                    cursor.extend_from_slice(b"\x1b[1;1R");
                }
                if !cursor.is_empty() {
                    self.write(&cursor)?;
                }
                self.screen.process(&bytes);
                self.total += bytes.len();
                ensure!(self.total < 4 * 1024 * 1024, "unbounded ConPTY output");
                if self.tail.len() > 4096 {
                    self.tail.drain(..self.tail.len() - 4096);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => thread::sleep(Duration::from_millis(10)),
        }
        Ok(())
    }

    fn until(&mut self, label: &str, predicate: impl Fn(&str) -> bool) -> Result<()> {
        let deadline = Instant::now() + WAIT;
        loop {
            self.drain_one()?;
            let screen = self.screen.screen().contents();
            if predicate(&screen) {
                return Ok(());
            }
            let status = self.child.try_wait()?;
            ensure!(
                status.is_none() && Instant::now() < deadline,
                "waiting for {label} (exit={status:?}); screen:\n{screen}\nConPTY tail: {:?}",
                String::from_utf8_lossy(&self.tail)
            );
        }
    }

    fn finish(mut self) -> Result<()> {
        self.write(b"/exit\r")?;
        let deadline = Instant::now() + WAIT;
        loop {
            self.drain_one()?;
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "Dial failed after /exit: {status}");
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "Dial did not exit; last screen:\n{}",
                self.screen.screen().contents()
            );
        }
        self.close();
        Ok(())
    }

    fn close(self) {
        // Unblock the bounded reader channel before closing the pseudoconsole and reaping the
        // process. NativePtyChild drains during Drop even if the assertion returned an error.
        drop(self.output);
        drop(self.child);
        let _ = self.reader.join();
    }
}

pub(super) fn exercise(bin: &Path) -> Result<()> {
    process::quiet_error_dialogs();
    journey(bin).context("private Windows ConPTY")
}

impl super::super::terminal_review::Terminal for Terminal {
    fn input(&mut self, bytes: &[u8]) -> Result<()> {
        self.write(bytes)
    }
    fn screen(&mut self, label: &str, predicate: impl Fn(&str) -> bool) -> Result<()> {
        self.until(label, predicate)
    }
}

pub(super) fn review(bin: &Path) -> Result<()> {
    use super::super::terminal_review;
    let provider = terminal_review::provider();
    let root = tempfile::tempdir()?;
    let (project, home, env) = fixture(root.path())?;
    let args = ["--model", "scripted", "--endpoint", &provider.url].map(OsString::from);
    let mut terminal = Terminal::open(bin, &args, &project, &env)?;
    terminal.until("interactive startup", |s| {
        s.contains("What are we building?") || s.contains("Ask anything")
    })?;
    terminal_review::exercise(&mut terminal, &project)?;
    terminal.finish()?;
    terminal_review::check_history(&project, &home)
}

fn fixture(
    root: &Path,
) -> Result<(
    std::path::PathBuf,
    std::path::PathBuf,
    Vec<(OsString, OsString)>,
)> {
    let [project, home, profile, appdata, temp] =
        ["project", "dial", "profile", "appdata", "temp"].map(|part| root.join(part));
    for dir in [&project, &home, &profile, &appdata, &temp] {
        fs::create_dir(dir)?;
    }
    fs::write(
        home.join("config.toml"),
        "approval = 'ask'\nintegrations = []\n[improve]\nenabled = false\n[memory]\nenabled = false\n[stats]\nenabled = false\n[sandbox]\nmode = 'off'\nallow_network = false\n",
    )?;
    let mut env: Vec<(OsString, OsString)> =
        ["SystemRoot", "SystemDrive", "windir", "ComSpec", "PATHEXT"]
            .into_iter()
            .filter_map(|key| env::var_os(key).map(|value| (key.into(), value)))
            .collect();
    let system = env::var_os("SystemRoot").context("Windows SystemRoot is missing")?;
    env.push((
        "PATH".into(),
        Path::new(&system).join("System32").into_os_string(),
    ));
    for (key, dir) in [
        ("DIAL_HOME", &home),
        ("USERPROFILE", &profile),
        ("HOME", &profile),
        ("APPDATA", &appdata),
        ("LOCALAPPDATA", &appdata),
        ("TEMP", &temp),
        ("TMP", &temp),
    ] {
        env.push((key.into(), dir.as_os_str().into()));
    }
    env.push(("DIAL_NO_BROWSER".into(), "1".into()));
    env.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
    Ok((project, home, env))
}

fn journey(bin: &Path) -> Result<()> {
    let root = tempfile::tempdir()?;
    let (project, home, env) = fixture(root.path())?;

    let prompt = "Try writing the fixture file.";
    let answer = "Fixture write was declined.";
    let provider = Server::new(vec![
        call(
            "write",
            json!({"path":"denied.txt","content":"must not exist"}),
        ),
        text(answer),
    ]);
    let model_args = ["--model", "scripted", "--endpoint", &provider.url];
    let descriptor = home.join("rpc-service.json");
    let args = model_args.map(OsString::from).to_vec();
    let open = |args: &[OsString]| Terminal::open(bin, args, &project, &env);
    let mut terminal = open(&args)?;
    terminal.until("interactive startup", |s| {
        s.contains("What are we building?") || s.contains("Ask anything")
    })?;
    terminal.write(format!("{prompt}\r").as_bytes())?;
    terminal.until("visible approval", |s| s.contains("Allow once"))?;
    ensure!(
        !project.join("denied.txt").try_exists()? && provider.requests.lock().len() == 1,
        "the tool ran or inference advanced before consent"
    );
    let layout = Layout::with_user_dir(&project, home.clone())?;
    terminal.write(b"\x1b")?;
    terminal.until("streamed reply after denial and idle composer", |s| {
        s.contains(answer) && s.contains("Ask anything")
    })?;
    terminal.finish()?;
    ensure!(
        !project.join("denied.txt").try_exists()?,
        "denied write took effect"
    );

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
            == 1
    );
    ensure!(
        saved.iter().any(|m| m["role"] == "tool"
            && m["content"]
                .as_str()
                .is_some_and(|s| s.to_ascii_lowercase().contains("denied"))),
        "tool denial missing from journal"
    );

    let mut resumed_args = args;
    resumed_args.extend(["--resume".into(), journals[0].id.clone().into()]);
    let mut resumed = open(&resumed_args)?;
    resumed.until("same journal reopened interactively", |s| {
        s.contains(answer) && s.contains("Ask anything")
    })?;
    resumed.finish()?;
    let requests = provider.requests.lock();
    ensure!(
        requests.len() == 2 && requests.iter().all(|r| r["stream"] == true),
        "expected exactly two streaming requests, with no replay on reopen"
    );
    ensure!(
        !descriptor.try_exists()?,
        "private terminal created a broker descriptor"
    );
    Ok(())
}
