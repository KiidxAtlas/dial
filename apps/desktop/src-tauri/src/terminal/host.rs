//! One detached login PTY per project. The host never takes commands to spawn: after
//! authentication the first attachment starts a login shell in the host's own cwd.
//! Client loss drops only the attachment; explicit Close or PTY EOF retires the host.
use super::{TerminalEvent, Terminals, login_shell, stream_output};
use dial_core::platform::{fs as platform_fs, process::spawn_detached};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

pub const HOST_FLAG: &str = "--terminal-host";
const TIMEOUT: Duration = Duration::from_secs(2);
const HISTORY: usize = 256 * 1024;
const MAX_FRAME: u64 = 4 * 1024 * 1024;

struct Endpoint {
    socket: PathBuf,
    key: PathBuf,
}

impl Endpoint {
    fn project(root: &Path) -> io::Result<Self> {
        // Keep sockaddr_un short even for long home directories. /tmp is sticky on
        // supported hosts. Never repair permissions or follow a pre-planted symlink.
        let uid = platform_fs::default_owner_key()?;
        let dir = PathBuf::from(format!("/tmp/dial-pty-{uid}"));
        Self::new(&dir, root)
    }

    fn new(dir: &Path, root: &Path) -> io::Result<Self> {
        if let Err(e) = DirBuilder::new().mode(0o700).create(dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        let meta = dir.symlink_metadata()?;
        if !meta.is_dir()
            || meta.mode() & 0o077 != 0
            || !platform_fs::path_owned_by_current_user(dir)?
        {
            return Err(io::Error::other("Unsafe terminal host directory"));
        }
        let root = root.canonicalize()?;
        let project = root.metadata()?;
        let identity = [
            project.dev().to_be_bytes().as_slice(),
            project.ino().to_be_bytes().as_slice(),
            root.as_os_str().as_encoded_bytes(),
        ]
        .concat();
        let name = dial_core::sha256_hex(&identity);
        let socket = dir.join(&name[..40]);
        Ok(Self {
            key: socket.with_extension("key"),
            socket,
        })
    }

    fn authenticate(&self, mut stream: UnixStream) -> io::Result<UnixStream> {
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut token = [0; 32];
        fs::File::open(&self.key)?.read_exact(&mut token)?;
        stream.write_all(&token)?;
        let mut ack = [0];
        stream.read_exact(&mut ack).map_err(|_| {
            io::Error::other("Persistent shell unavailable or attached in another window")
        })?;
        if ack != [1] {
            return Err(io::Error::other("Terminal host refused attachment"));
        }
        stream.set_read_timeout(None)?;
        Ok(stream)
    }

    fn start(&self, command: &mut Command) -> io::Result<UnixStream> {
        let mut child = spawn_detached(
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )?;
        thread::Builder::new()
            .name("dial-pty-reap".into())
            .spawn(move || {
                let _ = child.wait();
            })?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match UnixStream::connect(&self.socket) {
                Ok(stream) => return self.authenticate(stream),
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
    }
}

/// Authenticate before acquiring the application lock. No shell starts until the
/// caller rechecks the project and sends the initial size through `attach`.
pub(crate) fn connect(root: &Path) -> Result<UnixStream, String> {
    let open = || -> io::Result<_> {
        let endpoint = Endpoint::project(root)?;
        match UnixStream::connect(&endpoint.socket) {
            Ok(stream) => endpoint.authenticate(stream),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                endpoint.start(
                    Command::new(std::env::current_exe()?)
                        .arg(HOST_FLAG)
                        .current_dir(root),
                )
            }
            Err(e) => Err(e),
        }
    };
    open().map_err(|e| format!("Cannot connect to persistent shell: {e}"))
}

#[derive(Serialize, Deserialize)]
enum Request<'a> {
    Write(std::borrow::Cow<'a, str>),
    Resize(u16, u16),
    Close,
}

fn send(stream: &mut UnixStream, request: Request<'_>) -> Result<(), String> {
    let mut frame = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
    frame.push(b'\n');
    if frame.len() as u64 > MAX_FRAME {
        return Err("Terminal input too large".into());
    }
    stream.write_all(&frame).map_err(|e| {
        let _ = stream.shutdown(Shutdown::Both);
        format!("Lost persistent shell connection: {e}")
    })
}

fn receive(input: &mut BufReader<UnixStream>) -> io::Result<Request<'static>> {
    let mut frame = Vec::new();
    input.take(MAX_FRAME).read_until(b'\n', &mut frame)?;
    if frame.last() != Some(&b'\n') {
        return Err(io::Error::other("Missing or oversized terminal frame"));
    }
    Ok(serde_json::from_slice(&frame)?)
}

#[derive(Default)]
pub(super) struct Attachments(Arc<Mutex<HashMap<u32, UnixStream>>>);

impl Attachments {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u32, UnixStream>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn write(&self, id: u32, data: &str) -> Option<Result<(), String>> {
        self.lock()
            .get_mut(&id)
            .map(|s| send(s, Request::Write(data.into())))
    }
    pub(super) fn resize(&self, id: u32, cols: u16, rows: u16) -> Option<Result<(), String>> {
        self.lock()
            .get_mut(&id)
            .map(|s| send(s, Request::Resize(cols, rows)))
    }
    pub(super) fn close(&self, id: u32) {
        if let Some(mut stream) = self.lock().remove(&id) {
            let _ = send(&mut stream, Request::Close);
        }
    }
    pub(super) fn detach(&self, id: u32) -> bool {
        self.lock().remove(&id).is_some_and(|s| {
            let _ = s.shutdown(Shutdown::Both);
            true
        })
    }
    pub(super) fn detach_all(&self) {
        for (_, stream) in self.lock().drain() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl Terminals {
    pub(crate) fn attach(
        &mut self,
        mut stream: UnixStream,
        cols: u16,
        rows: u16,
        sink: impl Fn(TerminalEvent) + Send + 'static,
    ) -> Result<u32, String> {
        let mut reader = stream.try_clone().map_err(|e| e.to_string())?;
        send(&mut stream, Request::Resize(cols, rows))?;
        self.next += 1;
        let id = self.next;
        self.attached.lock().insert(id, stream);
        let clients = Attachments(Arc::clone(&self.attached.0));
        if let Err(e) = thread::Builder::new()
            .name(format!("dial-pty-{id}"))
            .spawn(move || {
                stream_output(&mut reader, id, &sink);
                clients.detach(id);
                sink(TerminalEvent::Exit { id });
            })
        {
            self.attached.detach(id);
            return Err(e.to_string());
        }
        Ok(id)
    }
}

// Parse before eviction: an OSC (e.g. clipboard data) can span reads and even
// exceed HISTORY. Keep only parser state, never the control string itself.
#[derive(Default, Clone, Copy)]
enum Ansi {
    #[default]
    Text,
    Escape,
    Intermediate,
    Csi,
    Osc,
    ControlString,
}

impl Ansi {
    /// True only for characters that belong in plain-text history.
    fn advance(&mut self, ch: char) -> bool {
        use Ansi::*;
        *self = match (*self, ch) {
            (_, '\x18' | '\x1a' | '\u{9c}') | (Osc, '\x07') => Text,
            // ESC interrupts any sequence, including the first half of ST (ESC \\).
            (_, '\x1b') => Escape,
            (Osc | ControlString, _) => return false,
            (Escape, '[') | (_, '\u{9b}') => Csi,
            (Escape, ']') | (_, '\u{9d}') => Osc,
            (Escape, 'P' | 'X' | '^' | '_') | (_, '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}') => {
                ControlString
            }
            (Escape | Intermediate, ' '..='/') => Intermediate,
            (Escape | Intermediate, '0'..='~') | (Csi, '@'..='~') => Text,
            (_, '\r' | '\n' | '\t') => return true,
            (_, _) if ch.is_control() => return false,
            (Csi, ' '..='?') => Csi,
            _ => {
                *self = Text;
                return true;
            }
        };
        false
    }
}

#[derive(Default)]
struct Output {
    history: VecDeque<u8>,
    ansi: Ansi,
    skip_tail: bool,
    view: Option<UnixStream>,
    ended: bool,
}

impl Output {
    fn event(&mut self, event: TerminalEvent) {
        match event {
            TerminalEvent::Data { data, .. } => {
                let mut live_start = 0;
                for (index, ch) in data.char_indices() {
                    if self.ansi.advance(ch) {
                        self.history.extend(ch.encode_utf8(&mut [0; 4]).as_bytes());
                    }
                    if self.skip_tail {
                        live_start = index + ch.len_utf8();
                        self.skip_tail = !matches!(self.ansi, Ansi::Text);
                    }
                }
                self.history
                    .drain(..self.history.len().saturating_sub(HISTORY));
                while self.history.front().is_some_and(|b| b & 0xc0 == 0x80) {
                    self.history.pop_front();
                }
                if let Some(view) = &mut self.view
                    && view.write_all(&data.as_bytes()[live_start..]).is_err()
                {
                    let _ = view.shutdown(Shutdown::Both);
                    self.view = None;
                }
            }
            TerminalEvent::Exit { .. } => {
                self.ended = true;
                if let Some(view) = self.view.take() {
                    let _ = view.shutdown(Shutdown::Both);
                }
            }
        }
    }

    fn replay(&mut self, mut stream: UnixStream) -> io::Result<()> {
        if self.ended {
            return Err(io::Error::other("Shell ended"));
        }
        // Never send historical queries or resume live output halfway through one.
        stream.write_all(self.history.make_contiguous())?;
        self.skip_tail = !matches!(self.ansi, Ansi::Text);
        self.view = Some(stream);
        Ok(())
    }
}

#[derive(Default)]
struct Host {
    terminals: Terminals,
    shell: Option<u32>,
    output: Arc<Mutex<Output>>,
}

impl Host {
    fn serve(&mut self, mut stream: UnixStream, token: &[u8; 32], root: &Path) -> io::Result<bool> {
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let mut key = [0; 32];
        stream.read_exact(&mut key)?;
        if key != *token {
            return Err(io::Error::other("Invalid terminal key"));
        }
        stream.write_all(&[1])?;
        let mut input = BufReader::new(stream);
        let Request::Resize(cols, rows) = receive(&mut input)? else {
            return Err(io::Error::other("Missing initial terminal size"));
        };
        input.get_ref().set_read_timeout(None)?;
        self.output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replay(input.get_ref().try_clone()?)?;
        let id = if let Some(id) = self.shell {
            self.terminals
                .resize(id, cols, rows)
                .map_err(io::Error::other)?;
            id
        } else {
            let output = Arc::clone(&self.output);
            let id = self
                .terminals
                .open(login_shell(root), cols, rows, move |event| {
                    output
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .event(event);
                })
                .map_err(io::Error::other)?;
            self.shell = Some(id);
            id
        };
        loop {
            match receive(&mut input)? {
                Request::Write(data) => {
                    self.terminals.write(id, &data).map_err(io::Error::other)?
                }
                Request::Resize(cols, rows) => self
                    .terminals
                    .resize(id, cols, rows)
                    .map_err(io::Error::other)?,
                Request::Close => return Ok(true),
            }
        }
    }
}

fn listen(endpoint: Endpoint, root: &Path) -> io::Result<()> {
    // Keep the lock inode stable across restarts. A stale socket can be unlinked
    // only after obtaining the exclusive lock; the key rotates on every start.
    let mut lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&endpoint.key)?;
    lock.try_lock().map_err(io::Error::from)?;
    let token: [u8; 32] = rand::random();
    lock.set_len(0)?;
    lock.write_all(&token)?;
    let _ = fs::remove_file(&endpoint.socket);
    let listener = UnixListener::bind(&endpoint.socket)?;
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + TIMEOUT * 3;
    let mut host = Host::default();
    while !host
        .output
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .ended
    {
        if host.shell.is_none() && Instant::now() > deadline {
            break;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                let stop = host.serve(stream, &token, root).unwrap_or(false);
                host.output
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .view = None;
                if stop {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(80))
            }
            Err(e) => return Err(e),
        }
    }
    fs::remove_file(endpoint.socket)?;
    lock.set_len(0)?;
    Ok(())
}

pub fn run_host() -> i32 {
    let run = || -> io::Result<()> {
        let root = std::env::current_dir()?;
        listen(Endpoint::project(&root)?, &root)
    };
    i32::from(run().is_err())
}

#[cfg(test)]
mod tests;
