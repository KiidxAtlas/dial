//! One live source per Desktop process. A kernel lock elects a sibling engine;
//! only new frames/samples cross the socket. Each subscriber owns its own retention.
use super::{Event, Frame, SttConfig, TICK, capture_paused, screen};
use dial_core::platform::{atomic, fs};
use std::{
    fs::{File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as transport;
#[cfg(windows)]
mod windows;
use transport::{Listener, Stream};
#[cfg(windows)]
use windows as transport;
#[cfg(test)]
mod tests;

#[cfg(dial_desktop_macos)]
pub(super) const DENIED: &str = "macOS Screen Recording permission denied. Allow Screen & System Audio Recording in System Settings, then restart replay.";

pub(super) fn wait_for_restart(stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        thread::park();
    }
}

#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    Screen,
    Audio,
    Microphone(&'a SttConfig),
}

// Only these settings affect Capture::start. Never put a device name or command
// in a socket path, or restart capture on unrelated transcription changes.
pub(super) fn microphone_input(stt: &SttConfig) -> String {
    dial_core::sha256_hex(format!(
        "{:?}:{:?}:{:?}",
        stt.capture, stt.input_device, stt.capture_command
    ))
}

impl Source<'_> {
    fn endpoint(self) -> Option<String> {
        match self {
            Self::Screen => Some(format!(
                "s{:04}",
                screen::buffer().frame_interval().as_millis()
            )),
            Self::Audio => Some("audio".into()),
            // A custom recorder may depend on the project's working directory.
            Self::Microphone(stt) if !stt.capture_command.is_empty() => None,
            Self::Microphone(stt) => Some(format!("m{}", &microphone_input(stt)[..24])),
        }
    }

    fn deliver(self, event: Event) {
        let buffer = screen::buffer();
        match (self, event) {
            (Self::Audio, Event::Audio(samples)) => buffer.push_audio(&samples),
            (Self::Microphone(_), Event::Audio(samples)) => buffer.push_microphone(&samples),
            (Self::Microphone(_), Event::Error(message)) => buffer.set_microphone_error(message),
            (Self::Screen, Event::Frame(frame)) => buffer.push(frame),
            (Self::Audio, Event::Error(message)) => buffer.set_audio_error(message),
            (Self::Screen, Event::Error(message)) => buffer.set_error(message),
            _ => (),
        }
    }
}

pub(super) fn run(
    source: Source<'_>,
    stop: &AtomicBool,
    produce: impl FnOnce(&AtomicBool, &mut dyn FnMut(Event)) + Send,
) {
    let Some(marker) = std::env::var_os("DIAL_DESKTOP_CAPTURE_PAUSE") else {
        return produce(stop, &mut |event| source.deliver(event));
    };
    let marker = PathBuf::from(marker);
    let Some(parent_dir) = marker.parent().filter(|dir| dir.is_absolute()) else {
        return source.deliver(Event::Error("invalid Desktop replay directory".into()));
    };
    let dir = parent_dir.join("replay");
    if capture_paused() {
        return;
    }
    let Some(name) = source.endpoint() else {
        return produce(stop, &mut |event| source.deliver(event));
    };
    let Ok(parent) = transport::parent() else {
        return source.deliver(Event::Error("cannot identify Desktop replay group".into()));
    };
    let path = dir.join(format!("{parent}-{name}"));
    while !stop.load(Ordering::Acquire) && !capture_paused() {
        match join(&path) {
            Ok(Role::Owner(_lease, listener)) => {
                serve(listener, &name, stop, |local, send| {
                    produce(local, &mut |event| {
                        if !local.load(Ordering::Acquire) && !stop.load(Ordering::Acquire) {
                            send(&event);
                            source.deliver(event);
                        }
                    })
                });
                let _ = std::fs::remove_file(path);
                return;
            }
            Ok(Role::Follower(mut stream)) => {
                // Bind the authenticated peer to its requested input as well. A
                // redirected endpoint must never feed microphone PCM to system audio.
                if stream.write_all(name.as_bytes()).is_err() {
                    thread::park_timeout(TICK);
                    continue;
                }
                while let Ok(event) = receive(&mut stream, stop) {
                    if stop.load(Ordering::Acquire) || capture_paused() {
                        return;
                    }
                    source.deliver(event);
                }
            }
            Err(error) => {
                source.deliver(Event::Error(format!("shared replay unavailable: {error}")))
            }
        }
        thread::park_timeout(TICK);
    }
}

enum Role {
    Owner(File, Listener),
    Follower(Stream),
}

fn join(path: &Path) -> io::Result<Role> {
    atomic::private_dir(path.parent().ok_or(io::ErrorKind::InvalidInput)?)
        .map_err(io::Error::other)?;
    let lock = path.with_extension("lock");
    let lease = match fs::create_new_owner_only(&lock) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            fs::open_nofollow_nonblocking(OpenOptions::new().read(true).write(true), &lock)?
        }
        Err(e) => return Err(e),
    };
    atomic::check_file(&lease).map_err(io::Error::other)?;
    match lease.try_lock() {
        Ok(()) => {
            // Only the lock holder may remove a stale endpoint after a crash.
            if path.try_exists()? {
                std::fs::remove_file(path)?;
            }
            let listener = transport::bind(path)?;
            Ok(Role::Owner(lease, listener))
        }
        Err(TryLockError::WouldBlock) => transport::connect(path).map(Role::Follower),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

// A slow engine must never block capture or shutdown. Bound each subscriber's
// backlog; disconnect laggards so they can rejoin at the live edge.
fn serve(
    mut listener: Listener,
    name: &str,
    stop: &AtomicBool,
    produce: impl FnOnce(&AtomicBool, &mut dyn FnMut(&Event)) + Send,
) {
    // Keep the listener on its creating thread (Windows has a pending overlapped
    // accept). Only the producer and connected writers need to run concurrently.
    let local = AtomicBool::new(false);
    let peers = parking_lot::Mutex::new(Vec::<crossbeam_channel::Sender<Arc<Vec<u8>>>>::new());
    let error = parking_lot::Mutex::new(None::<Arc<Vec<u8>>>);
    thread::scope(|scope| {
        let producer = scope.spawn(|| {
            produce(&local, &mut |event| {
                let mut last = error.lock();
                let mut peers = peers.lock();
                let failed = matches!(event, Event::Error(_));
                if !failed {
                    *last = None;
                }
                if (failed || !peers.is_empty())
                    && let Ok(bytes) = encode(event)
                {
                    let packet = Arc::new(bytes);
                    if failed {
                        *last = Some(packet.clone());
                    }
                    peers.retain(|peer| peer.try_send(packet.clone()).is_ok());
                }
            })
        });
        while !stop.load(Ordering::Acquire) && !producer.is_finished() && !capture_paused() {
            if let Ok(mut stream) = transport::accept(&mut listener) {
                let mut requested = vec![0; name.len()];
                if stream.read_exact(&mut requested).is_err() || requested != name.as_bytes() {
                    continue;
                }
                let (out, input) = crossbeam_channel::bounded::<Arc<Vec<u8>>>(8);
                let last = error.lock();
                if let Some(message) = &*last {
                    let _ = out.try_send(Arc::clone(message));
                }
                peers.lock().push(out);
                let local = &local;
                scope.spawn(move || {
                    while let Ok(packet) = input.recv() {
                        if local.load(Ordering::Acquire) || stream.write_all(&packet).is_err() {
                            break;
                        }
                    }
                });
            } else {
                thread::park_timeout(TICK);
            }
        }
        local.store(true, Ordering::Release);
        producer.thread().unpark();
        peers.lock().clear();
    });
}

fn encode(event: &Event) -> io::Result<Vec<u8>> {
    let mut packet = vec![0; 4];
    match event {
        Event::Frame(frame) => {
            packet.push(1);
            let meta = frame.metadata()?;
            packet.extend_from_slice(&(meta.len() as u32).to_le_bytes());
            packet.extend(meta);
            packet.extend_from_slice(&frame.jpeg);
        }
        Event::Audio(samples) => {
            packet.push(2);
            packet.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        }
        Event::Error(error) => {
            packet.push(3);
            packet.extend_from_slice(error.as_bytes());
        }
    }
    let size = (packet.len() - 4) as u32;
    packet[..4].copy_from_slice(&size.to_le_bytes());
    Ok(packet)
}

fn receive(stream: &mut Stream, stop: &AtomicBool) -> io::Result<Event> {
    let mut fill = |mut bytes: &mut [u8]| -> io::Result<()> {
        while !bytes.is_empty() && !stop.load(Ordering::Acquire) {
            match stream.read(bytes) {
                Ok(0) => break,
                Ok(n) => bytes = &mut bytes[n..],
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e),
            }
        }
        if bytes.is_empty() {
            Ok(())
        } else {
            Err(io::ErrorKind::UnexpectedEof.into())
        }
    };
    let mut header = [0; 4];
    fill(&mut header)?;
    let size = u32::from_le_bytes(header) as usize;
    if !(1..=16 << 20).contains(&size) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut packet = vec![0; size];
    fill(&mut packet)?;
    match packet.as_slice() {
        [1, a, b, c, d, rest @ ..] => {
            let len = u32::from_le_bytes([*a, *b, *c, *d]) as usize;
            let (meta, jpeg) = rest
                .split_at_checked(len)
                .ok_or(io::ErrorKind::InvalidData)?;
            Ok(Event::Frame(Frame::from_parts(meta, jpeg.to_vec())?))
        }
        [2, pcm @ ..] if pcm.len().is_multiple_of(2) => Ok(Event::Audio(
            pcm.as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(i16::from_le_bytes)
                .collect(),
        )),
        [3, text @ ..] => Ok(Event::Error(String::from_utf8_lossy(text).into_owned())),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}
