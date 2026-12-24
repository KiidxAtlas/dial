//! One live source per Desktop process. A kernel lock elects a sibling engine.
//!
//! Screen frames stay in the elected engine: siblings keep no copy and ask for the frames a read
//! needs over a short connection of their own, so memory does not grow with the number of open
//! chats. When that engine closes, its frames go with it and a sibling starts a new history.
//! Audio is small, so new samples are sent to every sibling and each keeps its own.
use super::{Event, Frame, SttConfig, TICK, capture_paused, screen};
use crate::tools::fs::system::screen::{FrameQuery, FrameReply};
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
    time::{Duration, Instant},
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
                if matches!(source, Source::Screen) {
                    let (path, name) = (path.clone(), query_name(&name));
                    screen::buffer()
                        .set_frame_source(Some(Arc::new(move |query| fetch(&path, &name, query))));
                }
                let stopped = || stop.load(Ordering::Acquire);
                while let Ok(event) = receive(&mut stream, &stopped) {
                    if stopped() || capture_paused() {
                        break;
                    }
                    source.deliver(event);
                }
                if matches!(source, Source::Screen) {
                    screen::buffer().set_frame_source(None);
                }
            }
            Err(error) => {
                source.deliver(Event::Error(format!("shared replay unavailable: {error}")))
            }
        }
        thread::park_timeout(TICK);
    }
}

/// How often followers of the screen hear that it is still recorded. It also finds closed ones.
const HEARTBEAT: Duration = Duration::from_secs(5);
/// Longest time one read of a sibling's frames may take.
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest time a stalled reader may hold up a reply, and with it the recorder's shutdown.
const REPLY_STALL: Duration = Duration::from_secs(1);

const FRAME: u8 = 1;
const AUDIO: u8 = 2;
const ERROR: u8 = 3;
const ALIVE: u8 = 4;
const QUERY: u8 = 5;
const REPLY: u8 = 6;

/// The name a sibling sends to read frames instead of following the source. Same length as `name`.
fn query_name(name: &str) -> String {
    format!("q{}", &name[1..])
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// Read frames from the recording sibling.
fn fetch(path: &Path, name: &str, query: FrameQuery) -> io::Result<FrameReply> {
    let deadline = Instant::now() + FETCH_TIMEOUT;
    let expired = || Instant::now() >= deadline;
    let mut stream = transport::connect(path)?;
    stream.write_all(name.as_bytes())?;
    stream.write_all(&packet(QUERY, &[&serde_json::to_vec(&query)?])?)?;
    let mut frames: Vec<Frame> = Vec::new();
    loop {
        let bytes = read_packet(&mut stream, &expired)?;
        match bytes.split_first() {
            Some((&FRAME, body)) => {
                let mut frame = decode_frame(body)?;
                // An empty image repeats the previous one, as the recorder stores it.
                if frame.jpeg.is_empty() {
                    frame.jpeg = frames.last().ok_or_else(invalid)?.jpeg.clone();
                }
                frames.push(frame);
            }
            Some((&REPLY, body)) => {
                let mut reply: FrameReply = serde_json::from_slice(body)?;
                reply.frames = frames;
                return Ok(reply);
            }
            _ => return Err(invalid()),
        }
    }
}

/// Answer one sibling's [`fetch`].
fn reply(stream: &mut Stream, closing: &AtomicBool) -> io::Result<()> {
    let deadline = Instant::now() + FETCH_TIMEOUT;
    let stopped = || closing.load(Ordering::Acquire) || Instant::now() >= deadline;
    let bytes = read_packet(stream, &stopped)?;
    let Some((&QUERY, body)) = bytes.split_first() else {
        return Err(invalid());
    };
    let reply = screen::buffer().answer(serde_json::from_slice(body)?);
    stream.set_write_timeout(Some(REPLY_STALL))?;
    let mut previous: Option<&Frame> = None;
    for frame in &reply.frames {
        if stopped() {
            return Ok(());
        }
        let repeated = previous.is_some_and(|last| Arc::ptr_eq(&last.jpeg, &frame.jpeg));
        stream.write_all(&encode_frame(frame, repeated)?)?;
        previous = Some(frame);
    }
    stream.write_all(&packet(REPLY, &[&serde_json::to_vec(&reply)?])?)?;
    // Closing a Windows pipe discards what the reader has not taken yet, so let it close first.
    let _ = read_packet(stream, &stopped);
    Ok(())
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
            let mut beat = Instant::now();
            produce(&local, &mut |event| {
                let mut last = error.lock();
                let mut peers = peers.lock();
                let failed = matches!(event, Event::Error(_));
                if !failed {
                    *last = None;
                }
                let event = if matches!(event, Event::Frame(_)) {
                    // Siblings ask for frames when they need them.
                    if beat.elapsed() < HEARTBEAT {
                        return;
                    }
                    beat = Instant::now();
                    &Event::Alive
                } else {
                    event
                };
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
        let query = query_name(name);
        while !stop.load(Ordering::Acquire) && !producer.is_finished() && !capture_paused() {
            if let Ok(mut stream) = transport::accept(&mut listener) {
                let mut requested = vec![0; name.len()];
                if stream.read_exact(&mut requested).is_err() {
                    continue;
                }
                if name.starts_with('s') && requested == query.as_bytes() {
                    let local = &local;
                    scope.spawn(move || {
                        let _ = reply(&mut stream, local);
                    });
                    continue;
                }
                if requested != name.as_bytes() {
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

/// A length-prefixed message: `kind`, then the parts.
fn packet(kind: u8, parts: &[&[u8]]) -> io::Result<Vec<u8>> {
    let size = 1 + parts.iter().map(|part| part.len()).sum::<usize>();
    let mut packet = Vec::with_capacity(4 + size);
    packet.extend_from_slice(&u32::try_from(size).map_err(|_| invalid())?.to_le_bytes());
    packet.push(kind);
    for part in parts {
        packet.extend_from_slice(part);
    }
    Ok(packet)
}

fn encode_frame(frame: &Frame, repeated: bool) -> io::Result<Vec<u8>> {
    let meta = frame.metadata()?;
    let jpeg: &[u8] = if repeated { &[] } else { &frame.jpeg };
    packet(FRAME, &[&(meta.len() as u32).to_le_bytes(), &meta, jpeg])
}

fn decode_frame(body: &[u8]) -> io::Result<Frame> {
    let (len, rest) = body.split_first_chunk::<4>().ok_or_else(invalid)?;
    let (meta, jpeg) = rest
        .split_at_checked(u32::from_le_bytes(*len) as usize)
        .ok_or_else(invalid)?;
    Ok(Frame::from_parts(meta, jpeg.to_vec())?)
}

fn encode(event: &Event) -> io::Result<Vec<u8>> {
    match event {
        Event::Frame(frame) => encode_frame(frame, false),
        Event::Audio(samples) => {
            let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            packet(AUDIO, &[&bytes])
        }
        Event::Error(error) => packet(ERROR, &[error.as_bytes()]),
        Event::Alive => packet(ALIVE, &[]),
    }
}

/// Read one message without its length, giving up once `stopped` says so.
fn read_packet(stream: &mut Stream, stopped: &dyn Fn() -> bool) -> io::Result<Vec<u8>> {
    let mut fill = |mut bytes: &mut [u8]| -> io::Result<()> {
        while !bytes.is_empty() && !stopped() {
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
        return Err(invalid());
    }
    let mut packet = vec![0; size];
    fill(&mut packet)?;
    Ok(packet)
}

fn receive(stream: &mut Stream, stopped: &dyn Fn() -> bool) -> io::Result<Event> {
    let bytes = read_packet(stream, stopped)?;
    match bytes.split_first() {
        Some((&AUDIO, pcm)) if pcm.len().is_multiple_of(2) => Ok(Event::Audio(
            pcm.as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(i16::from_le_bytes)
                .collect(),
        )),
        Some((&ERROR, text)) => Ok(Event::Error(String::from_utf8_lossy(text).into_owned())),
        Some((&ALIVE, _)) => Ok(Event::Alive),
        _ => Err(invalid()),
    }
}
