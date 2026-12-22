//! MLX is Apple Silicon only. Share requests, never a mutable HTTP port or kill authority.
use super::super::MAX_EMBED_RESPONSE;
use super::{Mutex, Worker, infer};
use crate::platform::{atomic, lock, process};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    os::unix::{
        fs::FileTypeExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(10);
const LIMIT: usize = MAX_EMBED_RESPONSE as usize;

pub(super) fn socket_path(home: &Path, python: &Path, model: &str, stamp: &str) -> Option<PathBuf> {
    if !home.is_absolute() {
        return None;
    }
    let mut hash = Sha256::new();
    for field in [
        b"mlx-text-v1".as_slice(),
        python.as_os_str().as_encoded_bytes(),
        model.as_bytes(),
        stamp.as_bytes(),
        std::env::current_exe().ok()?.as_os_str().as_encoded_bytes(),
    ] {
        hash.update(field);
        hash.update([0]);
    }
    let path = home
        .join("cache/mlx")
        .join(&dial_core::hex(&hash.finalize())[..32]);
    // Leave room for the terminator in Darwin's sockaddr_un.sun_path.
    (path.as_os_str().len() < 104).then_some(path)
}

pub(super) enum Role {
    Owner(Owner),
    Client(UnixStream),
    Private,
}

// The serving thread holds only a Weak between requests. Dropping the last local
// consumer can happen on that thread, so never join it from Drop.
pub(super) struct Owner {
    _lease: File,
    path: PathBuf,
    stop: Arc<AtomicBool>,
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = fs::remove_file(&self.path);
    }
}

pub(super) fn elect(
    path: &Path,
    worker: &Arc<Mutex<Worker>>,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Role> {
    let dir = path.parent().context("missing MLX cache directory")?;
    if atomic::prepare_protected_dir(dir).is_err() {
        return Ok(Role::Private);
    }
    let lease = lock::open_lock(&path.with_extension("lock"))?;
    loop {
        check(deadline, cancel)?;
        match lease.try_lock() {
            Ok(()) => {
                // A crash releases the kernel lock but can leave a socket behind.
                if let Ok(meta) = path.symlink_metadata() {
                    ensure!(meta.file_type().is_socket(), "unexpected MLX socket entry");
                    fs::remove_file(path)?;
                }
                let listener = UnixListener::bind(path)?;
                let owner = Owner {
                    _lease: lease,
                    path: path.to_owned(),
                    stop: Arc::new(AtomicBool::new(false)),
                };
                listener.set_nonblocking(true)?;
                let stop = owner.stop.clone();
                let weak = Arc::downgrade(worker);
                thread::Builder::new()
                    .name("mlx-embedding".into())
                    .spawn(move || serve(listener, weak, stop))?;
                return Ok(Role::Owner(owner));
            }
            Err(TryLockError::WouldBlock) => match UnixStream::connect(path) {
                Ok(stream) => {
                    process::verify_local_peer(&stream)?;
                    return Ok(Role::Client(stream));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    thread::sleep(TICK)
                }
                Err(e) => return Err(e.into()),
            },
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

fn check(deadline: Instant, cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Relaxed) && Instant::now() < deadline,
        "shared MLX request cancelled or timed out"
    );
    Ok(())
}

fn transfer(
    stream: &mut UnixStream,
    mut bytes: &mut [u8],
    send: bool,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<()> {
    while !bytes.is_empty() {
        check(deadline, cancel)?;
        let result = if send {
            stream.write(bytes)
        } else {
            stream.read(bytes)
        };
        match result {
            Ok(0) => anyhow::bail!("shared MLX worker disconnected"),
            Ok(n) => bytes = &mut bytes[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn exchange(
    stream: &mut UnixStream,
    mut body: Vec<u8>,
    sending: bool,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    ensure!(body.len() <= LIMIT, "MLX request too large");
    let mut size = (body.len() as u32).to_be_bytes();
    transfer(stream, &mut size, sending, deadline, cancel)?;
    let len = u32::from_be_bytes(size) as usize;
    ensure!(len > 0 && len <= LIMIT, "invalid MLX frame size");
    body.resize(len, 0);
    transfer(stream, &mut body, sending, deadline, cancel)?;
    Ok(body)
}

fn configure(stream: &UnixStream) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(TICK))?;
    stream.set_write_timeout(Some(TICK))
}

pub(super) fn request(
    mut stream: UnixStream,
    inputs: &[String],
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Vec<Vec<f32>>> {
    configure(&stream)?;
    let body = serde_json::to_vec(&(
        deadline
            .saturating_duration_since(Instant::now())
            .as_millis(),
        inputs,
    ))?;
    exchange(&mut stream, body, true, deadline, cancel)?;
    let bytes = exchange(&mut stream, Vec::new(), false, deadline, cancel)?;
    let vectors: Vec<Vec<f32>> = serde_json::from_slice(&bytes)?;
    let width = vectors.first().map_or(0, Vec::len);
    ensure!(
        width > 0
            && vectors.len() == inputs.len()
            && vectors
                .iter()
                .all(|v| v.len() == width && v.iter().all(|x| x.is_finite())),
        "invalid shared MLX vectors"
    );
    Ok(vectors)
}

fn serve(listener: UnixListener, worker: Weak<Mutex<Worker>>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                // Never forward raw model errors or log a peer's private text.
                let _ = respond(&mut stream, &worker, &stop);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                // Sleep in the kernel rather than waking an idle model 100 times a second.
                let _ = crate::platform::io::wait_readable(&listener, Duration::from_secs(1));
            }
            Err(_) => thread::sleep(TICK),
        }
    }
}

fn respond(stream: &mut UnixStream, worker: &Weak<Mutex<Worker>>, stop: &AtomicBool) -> Result<()> {
    process::verify_local_peer(stream)?;
    configure(stream)?;
    let start = Instant::now();
    let bytes = exchange(
        stream,
        Vec::new(),
        false,
        start + Duration::from_secs(2),
        stop,
    )?;
    let (millis, inputs): (u64, Vec<String>) = serde_json::from_slice(&bytes)?;
    ensure!(!inputs.is_empty(), "empty MLX request");
    let deadline = start + Duration::from_millis(millis.min(120_000));
    let worker = worker.upgrade().context("MLX owner stopped")?;
    let vectors = {
        let mut worker = worker.try_lock_until(deadline).context("MLX busy")?;
        check(deadline, stop)?;
        // A queued client may have already exhausted its own recall deadline.
        // The protocol sends exactly one frame, so readable here means EOF or extra data.
        ensure!(
            !crate::platform::io::wait_readable(stream, Duration::ZERO)?,
            "MLX client disconnected"
        );
        let cancel = Arc::new(AtomicBool::new(false));
        let _guard = super::super::super::DeadlineGuard::start(
            deadline.saturating_duration_since(Instant::now()),
            cancel.clone(),
        );
        let server = worker.server.as_ref().context("MLX not ready")?;
        if !server.is_running() {
            worker.owner = None;
            anyhow::bail!("MLX exited");
        }
        infer(server, &inputs, deadline, cancel)?
    };
    exchange(stream, serde_json::to_vec(&vectors)?, true, deadline, stop)?;
    Ok(())
}

#[cfg(test)]
mod tests;
