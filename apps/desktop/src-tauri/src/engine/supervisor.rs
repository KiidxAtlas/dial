//! One private RPC process per opted-in project. The supervisor keeps draining the
//! engine without a window; it never queues user input or answers requests itself.
use super::{CONNECT_TIMEOUT, SHUTDOWN};
use dial_client::{Client, Launch, MAX_FRAME_BYTES};
use dial_core::platform::{fs as platform_fs, process};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

pub const FLAG: &str = "--desktop-session-host";
const LEASE: Duration = Duration::from_secs(24 * 3600);

// Only the owner can traverse the socket directory. Include the engine and
// launch options so an invocation with different permissions cannot inherit work.
fn endpoint(
    root: &Path,
    program: &OsStr,
    home: &OsStr,
    args: impl Iterator<Item = impl AsRef<OsStr>>,
) -> io::Result<PathBuf> {
    let uid = platform_fs::default_owner_key()?;
    let base = PathBuf::from(format!("/tmp/dial-chat-{uid}"));
    if let Err(err) = fs::DirBuilder::new().mode(0o700).create(&base)
        && err.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(err);
    }
    let dir = base.symlink_metadata()?;
    if !dir.is_dir() || dir.mode() & 0o077 != 0 || !platform_fs::path_owned_by_current_user(&base)?
    {
        return Err(io::Error::other("Unsafe chat host directory"));
    }
    let project = root.metadata()?;
    let mut digest = Sha256::new();
    digest.update(project.dev().to_be_bytes());
    digest.update(project.ino().to_be_bytes());
    for part in [root.canonicalize()?.as_os_str(), program, home] {
        digest.update(part.as_encoded_bytes());
        digest.update([0]);
    }
    for arg in args {
        digest.update(arg.as_ref().as_encoded_bytes());
        digest.update([0]);
    }
    Ok(base.join(&dial_core::hex(&digest.finalize())[..40]))
}

struct Writer(UnixStream);
impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Write);
    }
}

pub(super) fn connect(launch: &Launch) -> Result<Client, String> {
    let executable = std::env::current_exe().map_err(|err| err.to_string())?;
    let stream = open(&launch.command(), &executable)
        .map_err(|err| format!("Could not open the project session host: {err}"))?;
    attach(stream).map_err(|err| {
        format!(
            "Could not attach to the project session (check whether another window owns it): {err}"
        )
    })
}

fn open(engine: &Command, executable: &Path) -> io::Result<UnixStream> {
    let root = engine
        .get_current_dir()
        .ok_or(io::ErrorKind::InvalidInput)?;
    let inherited = std::env::var_os("DIAL_HOME").unwrap_or_default();
    let home = engine
        .get_envs()
        .find(|(key, _)| *key == "DIAL_HOME")
        .and_then(|(_, v)| v)
        .unwrap_or(&inherited);
    let socket = endpoint(root, engine.get_program(), home, engine.get_args())?;
    match UnixStream::connect(&socket) {
        Ok(stream) => return Ok(stream),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) => {}
        Err(error) => return Err(error),
    }
    let mut host = Command::new(executable);
    host.arg(FLAG)
        .arg(engine.get_program())
        .args(engine.get_args())
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (key, value) in engine.get_envs() {
        if let Some(value) = value {
            host.env(key, value);
        }
    }
    let mut child = process::spawn_detached(&mut host)?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    let deadline = Instant::now() + SHUTDOWN;
    loop {
        match UnixStream::connect(&socket) {
            Ok(stream) => return Ok(stream),
            Err(error) if Instant::now() >= deadline => return Err(error),
            Err(_) => thread::sleep(Duration::from_millis(25)),
        }
    }
}

fn attach(stream: UnixStream) -> Result<Client, String> {
    let setup = || -> io::Result<_> {
        stream.set_read_timeout(Some(SHUTDOWN))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let header = read_frame(&mut reader)?;
        let continuation: Option<(Value, u32, u64)> = serde_json::from_value(header)?;
        stream.set_read_timeout(None)?;
        Ok((Writer(stream), reader, continuation))
    };
    let (writer, reader, continuation) = setup().map_err(|err| err.to_string())?;
    Client::connect_supervised(writer, reader, CONNECT_TIMEOUT, continuation)
        .map_err(|err| err.to_string())
}

fn read_frame(input: &mut impl BufRead) -> io::Result<Value> {
    let mut line = Vec::new();
    input
        .take(MAX_FRAME_BYTES as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_slice(&line)?)
}
fn send(output: &mut impl Write, value: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    output.write_all(&line)
}

// No transcript cache or disk journal here. Restore pending decisions immediately;
// Desktop's normal read-only recovery reloads the authoritative history when idle.
#[derive(Default)]
struct State {
    ready: Value,
    version: Option<u32>,
    hello: Option<u64>,
    next: u64,
    turns: HashSet<u64>,
    approvals: Vec<Value>,
    question: Value,
}
impl State {
    fn request(&mut self, frame: &Value) -> io::Result<()> {
        let id = frame["id"]
            .as_u64()
            .filter(|id| *id >= self.next && *id < i64::MAX as u64)
            .ok_or(io::ErrorKind::InvalidData)?;
        self.next = id + 1;
        match frame["method"].as_str() {
            Some("hello") => self.hello = Some(id),
            Some("send" | "retry" | "live_listen") => {
                self.turns.insert(id);
            }
            _ => (),
        }
        Ok(())
    }
    fn observe(&mut self, frame: &Value) {
        if let Some(kind) = frame["event"].as_str() {
            match kind {
                "ready" => self.ready = frame.clone(),
                "active_session" => {
                    self.ready["session_id"] = frame["session_id"].clone();
                    self.approvals.clear();
                    self.question = Value::Null;
                }
                "approval" | "approval_resolved" => {
                    self.approvals
                        .retain(|old| old["approval_id"] != frame["approval_id"]);
                    if kind == "approval" {
                        self.approvals.push(frame.clone());
                    }
                }
                "question" => self.question = frame["request"].clone(),
                "question_closed" if self.question["question_id"] == frame["question_id"] => {
                    self.question = Value::Null
                }
                _ => (),
            }
            if frame["seq"].is_u64() {
                self.ready["seq"] = frame["seq"].clone();
            }
        } else if let Some(id) = frame["id"].as_u64() {
            self.turns.remove(&id);
            if self.hello == Some(id) {
                self.version = frame["result"]["protocol_version"]
                    .as_u64()
                    .and_then(|v| v.try_into().ok());
            }
        }
    }
    fn header(&self) -> Option<Value> {
        let version = self.version?;
        let mut ready = self.ready.clone();
        ready["desktop_continuation"] = json!({"session_id":ready["session_id"],"seq":ready["seq"],
            "messages":[],"todo":[],"busy":!self.turns.is_empty(),"pending_approvals":self.approvals,"question":self.question});
        Some(json!([ready, version, self.next]))
    }
}

enum Input {
    Attach(UnixStream),
    Engine(Option<Value>),
    Controller(u64, Option<Value>),
}
fn read_loop(
    input: impl Read + Send + 'static,
    tx: SyncSender<Input>,
    wrap: impl Fn(Option<Value>) -> Input + Send + 'static,
) {
    thread::spawn(move || {
        let mut reader = BufReader::new(input);
        while let Ok(frame) = read_frame(&mut reader) {
            if tx.send(wrap(Some(frame))).is_err() {
                return;
            }
        }
        let _ = tx.send(wrap(None));
    });
}

fn pump(
    listener: UnixListener,
    mut stream: UnixStream,
    mut stdin: impl Write,
    stdout: impl Read + Send + 'static,
    lease: Duration,
) -> io::Result<()> {
    let (tx, rx) = mpsc::sync_channel(8);
    let incoming = tx.clone();
    thread::spawn(move || {
        for peer in listener.incoming().flatten() {
            if incoming.send(Input::Attach(peer)).is_err() {
                break;
            }
        }
    });
    stream.set_write_timeout(Some(SHUTDOWN))?;
    send(&mut stream, &Value::Null)?;
    read_loop(stream.try_clone()?, tx.clone(), |frame| {
        Input::Controller(0, frame)
    });
    read_loop(stdout, tx.clone(), Input::Engine);
    let mut controller = Some(stream);
    let mut state = State::default();
    let mut generation = 0;
    let mut first = 1;
    let mut detached = Instant::now();
    let mut stopping = false;
    loop {
        let wait = if controller.is_some() {
            lease
        } else {
            lease.saturating_sub(detached.elapsed())
        };
        if wait.is_zero() {
            return Ok(());
        }
        match rx.recv_timeout(wait) {
            Err(_) if controller.is_some() => continue,
            Err(_) | Ok(Input::Engine(None)) => return Ok(()),
            Ok(Input::Attach(mut peer)) => {
                if stopping || controller.is_some() {
                    continue;
                }
                let Some(header) = state.header() else {
                    return Ok(());
                };
                peer.set_write_timeout(Some(SHUTDOWN))?;
                if send(&mut peer, &header).is_err() {
                    continue;
                }
                generation += 1;
                first = state.next;
                read_loop(peer.try_clone()?, tx.clone(), move |frame| {
                    Input::Controller(generation, frame)
                });
                controller = Some(peer);
            }
            Ok(Input::Controller(id, frame)) => {
                if id != generation || controller.is_none() {
                    continue;
                }
                if let Some(frame) = frame {
                    state.request(&frame)?;
                    // Shutdown revokes the lease even if a busy engine refuses
                    // the RPC or the controller exits before its reply arrives.
                    stopping |= frame["method"] == "shutdown";
                    send(&mut stdin, &frame)?;
                } else {
                    controller = None;
                    detached = Instant::now();
                    if stopping || state.version.is_none() {
                        return Ok(());
                    }
                }
            }
            Ok(Input::Engine(Some(frame))) => {
                state.observe(&frame);
                // Late responses belong only to the old controller. Never reissue a write.
                if !frame["event"].is_string() && frame["id"].as_u64().is_some_and(|id| id < first)
                {
                    continue;
                }
                if let Some(peer) = controller.as_mut()
                    && send(peer, &frame).is_err()
                {
                    let _ = peer.shutdown(Shutdown::Both);
                    controller = None;
                    detached = Instant::now();
                    if stopping || state.version.is_none() {
                        return Ok(());
                    }
                }
            }
        }
    }
}

fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(2);
    let program = args.next().ok_or(io::ErrorKind::InvalidInput)?;
    let args: Vec<_> = args.collect();
    let socket = endpoint(
        &std::env::current_dir()?,
        &program,
        &std::env::var_os("DIAL_HOME").unwrap_or_default(),
        args.iter(),
    )?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(socket.with_extension("lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    if socket.exists() {
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    let result = supervise(listener, Command::new(program).args(args));
    let _ = fs::remove_file(socket);
    result
}

fn supervise(listener: UnixListener, command: &mut Command) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let peer = loop {
        match listener.accept() {
            Ok((peer, _)) => break peer,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(25))
            }
            Err(error) => return Err(error),
        }
    };
    listener.set_nonblocking(false)?;
    peer.set_nonblocking(false)?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = pump(
        listener,
        peer,
        child.stdin.take().expect("supervised RPC stdin was piped"),
        child
            .stdout
            .take()
            .expect("supervised RPC stdout was piped"),
        LEASE,
    );
    let deadline = Instant::now() + SHUTDOWN;
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait()?;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    result
}

/// Entry point for the detached helper. Do not log launch options or RPC data.
pub fn serve() -> i32 {
    i32::from(run().is_err())
}

#[cfg(test)]
mod tests;
