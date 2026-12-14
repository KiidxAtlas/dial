//! The screen replay recorder. While `replay.enabled` is on, one background thread captures the
//! whole desktop `replay.fps` times a second into the in-memory buffer behind `read sys://screen`
//! ([`crate::tools::fs::system::screen`]). It uses its own [`DesktopSession`], so it never moves
//! the agent's coordinate frame or waits in the agent's queue.
//!
//! [`reconcile`] is the only control: every agent build and every `replay_status` call apply the
//! current configuration, starting, resizing or stopping the recorder. Stopping drops all frames.
//! Wayland is not supported: its portals show a picker or prompt for each capture.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use parking_lot::Mutex;

use super::desktop::{CaptureCaps, DesktopSession};
use crate::config::{types::Config, voice::SttConfig};
use crate::tools::fs::system::screen::{self, FocusContext, Frame, MAX_EDGE};
use dial_tools::voice::{capture::Capture, wav};

/// Wait after a failed capture before trying again, so a missing permission is not hammered.
const RETRY_AFTER: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(100);

mod audio;
mod shared;
#[cfg(test)]
mod tests;

struct Recorder {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    fn running(slot: &Option<Self>) -> bool {
        slot.as_ref()
            .is_some_and(|r| r.thread.as_ref().is_some_and(|t| !t.is_finished()))
    }

    fn start(name: &str, body: impl FnOnce(&AtomicBool) + Send + 'static) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || body(&flag))
            .map(|thread| Self {
                stop,
                thread: Some(thread),
            })
            .map_err(|error| format!("could not start the {name} thread: {error}"))
    }

    fn stop_and_join<const N: usize>(recorders: [Option<Self>; N]) {
        // Signal every device before waiting: a blocked screen capture must not leave
        // the microphone or system audio running while Desktop waits for confirmation.
        for recorder in recorders.iter().flatten() {
            recorder.stop.store(true, Ordering::Release);
        }
        for thread in recorders.into_iter().flatten().filter_map(|r| r.thread) {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
struct Recorders {
    screen: Option<Recorder>,
    audio: Option<Recorder>,
    microphone: Option<Recorder>,
}

fn recorders() -> &'static Mutex<Recorders> {
    static RECORDERS: Mutex<Recorders> = Mutex::new(Recorders {
        screen: None,
        audio: None,
        microphone: None,
    });
    &RECORDERS
}

/// Desktop supplies its own private pause marker to each RPC child. Read it under the
/// recorder lock so an agent rebuild cannot race a newer pause. Other clients are unaffected.
pub fn capture_paused() -> bool {
    std::env::var_os("DIAL_DESKTOP_CAPTURE_PAUSE")
        .is_some_and(|path| std::path::Path::new(&path).try_exists().unwrap_or(true))
}

/// Bring the recorders in line with `config`.
pub fn reconcile(config: &Config) {
    let replay = &config.replay;
    let mut slots = recorders().lock();
    if !replay.enabled || capture_paused() {
        screen::buffer().set_recording(false, replay.seconds);
        Recorder::stop_and_join([
            slots.screen.take(),
            slots.audio.take(),
            slots.microphone.take(),
        ]);
        return;
    }
    // Name replay sounds with the system's on-device classifier where there is one.
    #[cfg(dial_desktop_macos)]
    screen::sound::set_classifier(
        crate::computer::desktop::macos_sound_classifier,
        "Apple's on-device sound classifier",
    );
    screen::buffer().set_rate(replay.fps);
    screen::buffer().set_recording(true, replay.seconds);
    if !Recorder::running(&slots.screen) {
        match Recorder::start("dial-screen-replay", record) {
            Ok(recorder) => slots.screen = Some(recorder),
            Err(error) => screen::buffer().set_error(error),
        }
    }
    let buffer = screen::buffer();
    buffer.set_audio(replay.audio);
    if !replay.audio {
        Recorder::stop_and_join([slots.audio.take()]);
    } else if !Recorder::running(&slots.audio) {
        match Recorder::start("dial-replay-audio", record_audio) {
            Ok(recorder) => slots.audio = Some(recorder),
            Err(error) => buffer.set_audio_error(error),
        }
    }

    buffer.set_microphone(replay.microphone);
    if !replay.microphone {
        // Wait for capture to close so a quick off/on cannot accept old microphone samples.
        Recorder::stop_and_join([slots.microphone.take()]);
    } else if !Recorder::running(&slots.microphone) {
        let stt = config.voice.stt.clone();
        match Recorder::start("dial-replay-microphone", move |stop| {
            record_microphone(&stt, stop)
        }) {
            Ok(recorder) => slots.microphone = Some(recorder),
            Err(error) => buffer.set_microphone_error(error),
        }
    }
}

fn record_microphone(config: &SttConfig, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        let error = match Capture::start(config, stop) {
            Err(error) => format!("{error:#}"),
            Ok((_capture, input)) => loop {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                match input.recv_timeout(TICK) {
                    Ok(Ok(chunk)) => {
                        let samples: Vec<_> = chunk.samples.into_iter().map(wav::to_i16).collect();
                        screen::buffer().push_microphone(&samples);
                    }
                    Ok(Err(error)) => break error,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        break "Microphone capture stopped".into();
                    }
                }
            },
        };
        screen::buffer().set_microphone_error(error);
        wait_after_audio_error(stop);
    }
}

fn wait_after_audio_error(stop: &AtomicBool) {
    // A missing tool or permission will not fix itself within seconds.
    let until = Instant::now() + RETRY_AFTER * 6;
    while !stop.load(Ordering::Acquire) && Instant::now() < until {
        std::thread::sleep(TICK);
    }
}

/// Why this host cannot record a replay, if it cannot.
fn unsupported(session: &DesktopSession) -> Option<String> {
    match session.capabilities() {
        Ok(caps) if caps.display_server.as_deref() == Some("wayland") => Some(
            "screen replay is not available on Wayland, where each capture needs a portal prompt"
                .into(),
        ),
        Ok(caps) if !caps.capture => {
            Some(format!("screen capture is unavailable ({})", caps.backend))
        }
        Ok(_) => None,
        Err(error) => Some(format!("screen capture is unavailable: {error}")),
    }
}

fn record(stop: &AtomicBool) {
    shared::run(shared::Source::Screen, stop, record_frames);
}

enum Event {
    Frame(Frame),
    Error(String),
    Audio(Vec<i16>),
}

fn record_audio(stop: &AtomicBool) {
    shared::run(shared::Source::Audio, stop, |stop, emit| {
        while !stop.load(Ordering::Acquire) {
            #[cfg(dial_desktop_macos)]
            if !super::desktop::capture_permission() {
                emit(Event::Error(shared::DENIED.into()));
                wait_after_audio_error(stop);
                continue;
            }
            match audio::run(stop, emit) {
                Ok(()) => return,
                Err(audio::Failure::Other(error)) => emit(Event::Error(error)),
                #[cfg(dial_desktop_macos)]
                Err(audio::Failure::Denied) => {
                    emit(Event::Error(shared::DENIED.into()));
                    shared::wait_for_restart(stop);
                    return;
                }
            }
            wait_after_audio_error(stop);
        }
    });
}

fn record_frames(stop: &AtomicBool, emit: &mut dyn FnMut(Event)) {
    let buffer = screen::buffer();
    let session = match DesktopSession::for_replay() {
        Ok(session) => session,
        Err(error) => {
            emit(Event::Error(format!(
                "screen capture is unavailable: {error}"
            )));
            return;
        }
    };
    #[cfg(dial_desktop_macos)]
    while !super::desktop::capture_permission() {
        emit(Event::Error(shared::DENIED.into()));
        wait_after_audio_error(stop);
        if stop.load(Ordering::Acquire) {
            return;
        }
    }
    if let Some(reason) = unsupported(&session) {
        emit(Event::Error(reason));
        return;
    }
    let caps = CaptureCaps {
        max_width: Some(MAX_EDGE),
        max_height: Some(MAX_EDGE),
    };
    while !stop.load(Ordering::Acquire) {
        let started = Instant::now();
        let wait = match capture(&session, &caps) {
            Ok(mut frame) => {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                frame.focus = focused_context(&session);
                if stop.load(Ordering::Acquire) {
                    return;
                }
                emit(Event::Frame(frame));
                buffer.frame_interval()
            }
            Err(error) => {
                emit(Event::Error(error.to_string()));
                if error.code == super::desktop::error::ErrorCode::PermissionDenied {
                    shared::wait_for_restart(stop);
                    return;
                }
                RETRY_AFTER
            }
        };
        let until = started + wait;
        while !stop.load(Ordering::Acquire) {
            let now = Instant::now();
            if now >= until {
                break;
            }
            std::thread::sleep(TICK.min(until - now));
        }
    }
}

fn capture(
    session: &DesktopSession,
    caps: &CaptureCaps,
) -> Result<Frame, super::desktop::DesktopError> {
    let failed = |message| {
        super::desktop::DesktopError::new(super::desktop::error::ErrorCode::CaptureFailed, message)
    };
    let at = SystemTime::now();
    let shot = session.capture("desktop".into(), Some(caps.clone()))?;
    let image = image::load_from_memory_with_format(&shot.data, image::ImageFormat::Png)
        .map_err(|error| failed(format!("could not decode the screen capture: {error}")))?
        .to_rgba8();
    Frame::encode(at, &image).map_err(failed)
}

fn focused_context(session: &DesktopSession) -> FocusContext {
    // Use the capture backend's focus flag, not window ordering. A missing or failed sample
    // must not prevent recording a frame or borrow a previous window's metadata.
    let Some(window) = session
        .list_windows()
        .ok()
        .and_then(|windows| windows.into_iter().find(|window| window.focused))
    else {
        return FocusContext::default();
    };
    #[cfg(dial_desktop_macos)]
    let control = super::desktop::replay_control_title(&window);
    #[cfg(not(dial_desktop_macos))]
    let control: Option<String> = None;
    FocusContext::new(Some(&window.app), Some(&window.title), control.as_deref())
}
