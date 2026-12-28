//! The screen replay recorder. While replay is enabled for this process, one background thread
//! captures the desktop up to `replay.fps` times a second into the buffer behind `read sys://screen`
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
/// How often a still screen is recorded.
const STILL_INTERVAL: Duration = Duration::from_secs(1);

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
            if let Some(thread) = &recorder.thread {
                thread.thread().unpark();
            }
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
    fps: u32,
    microphone_input: Option<String>,
}

fn recorders() -> &'static Mutex<Recorders> {
    static RECORDERS: Mutex<Recorders> = Mutex::new(Recorders {
        screen: None,
        audio: None,
        microphone: None,
        fps: 0,
        microphone_input: None,
    });
    &RECORDERS
}

/// Desktop supplies its own private pause marker to each RPC child. Read it under the
/// recorder lock so an agent rebuild cannot race a newer pause. Other clients are unaffected.
pub fn capture_paused() -> bool {
    std::env::var_os("DIAL_DESKTOP_CAPTURE_PAUSE")
        .is_some_and(|path| std::path::Path::new(&path).try_exists().unwrap_or(true))
}

/// Desktop launches its engines with a shared pause marker, even when not paused.
pub fn enabled(config: &Config) -> bool {
    config
        .replay
        .enabled_for(std::env::var_os("DIAL_DESKTOP_CAPTURE_PAUSE").is_some())
}

/// Bring the recorders in line with `config`.
pub fn reconcile(config: &Config) {
    let replay = &config.replay;
    let mut slots = recorders().lock();
    if !enabled(config) || capture_paused() {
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
    let buffer = screen::buffer();
    let stt = &config.voice.stt;
    let input = replay.microphone.then(|| shared::microphone_input(stt));
    let change_input = slots.microphone_input != input;
    let change_rate = slots.fps != replay.fps;
    if change_input {
        // Don't carry samples or subscriptions over a device/backend change.
        buffer.set_microphone(false);
    }
    if !replay.audio {
        buffer.set_audio(false);
    }
    // Signal changes together. A producer must never change cadence underneath
    // subscribers, or leave a disabled source live while the screen closes.
    Recorder::stop_and_join([
        slots.screen.take_if(|_| change_rate),
        slots.audio.take_if(|_| !replay.audio),
        slots.microphone.take_if(|_| change_input),
    ]);
    slots.fps = replay.fps;
    slots.microphone_input = input;
    buffer.set_rate(replay.fps);
    buffer.set_recording(true, replay.seconds);
    if !Recorder::running(&slots.screen) {
        match Recorder::start("dial-screen-replay", record) {
            Ok(recorder) => slots.screen = Some(recorder),
            Err(error) => buffer.set_error(error),
        }
    }
    buffer.set_audio(replay.audio);
    if replay.audio && !Recorder::running(&slots.audio) {
        match Recorder::start("dial-replay-audio", record_audio) {
            Ok(recorder) => slots.audio = Some(recorder),
            Err(error) => buffer.set_audio_error(error),
        }
    }

    buffer.set_microphone(replay.microphone);
    if replay.microphone && !Recorder::running(&slots.microphone) {
        let stt = stt.clone();
        match Recorder::start("dial-replay-microphone", move |stop| {
            shared::run(shared::Source::Microphone(&stt), stop, |stop, emit| {
                record_microphone(&stt, stop, emit)
            })
        }) {
            Ok(recorder) => slots.microphone = Some(recorder),
            Err(error) => buffer.set_microphone_error(error),
        }
    }
}

fn record_microphone(config: &SttConfig, stop: &AtomicBool, emit: &mut dyn FnMut(Event)) {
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
                        emit(Event::Audio(samples));
                    }
                    Ok(Err(error)) => break error,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        break "Microphone capture stopped".into();
                    }
                }
            },
        };
        emit(Event::Error(error));
        wait_after_audio_error(stop);
    }
}

fn wait_after_audio_error(stop: &AtomicBool) {
    // A missing tool or permission will not fix itself within seconds.
    wait_until(stop, Instant::now() + RETRY_AFTER * 6);
}

// Both standalone recorders and shared producers are unparked on shutdown.
fn wait_until(stop: &AtomicBool, until: Instant) {
    while !stop.load(Ordering::Acquire) {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        std::thread::park_timeout(remaining);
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

/// What a recorder reports. Frames stay in the recording process; see [`shared`].
enum Event {
    Frame(Frame),
    Error(String),
    Audio(Vec<i16>),
    /// Still recording. Sent to siblings, which get no frames.
    Alive,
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
    let mut previous: Option<ReplaySample> = None;
    // Set once the backend reports "nothing drawn": polling it is then nearly free, so a still
    // screen needs no slower rate and the next change is seen at full speed.
    let mut streaming = false;
    let mut emitted = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let started = Instant::now();
        let at = SystemTime::now();
        let active = buffer.frame_interval();
        let sampled = session.replay_pixels(caps.clone(), active);
        if stop.load(Ordering::Acquire) {
            return;
        }
        let sampled = match sampled {
            Ok(None) => {
                streaming = true;
                // Keep the history current without storing the same moment many times.
                if let Some(sample) = &mut previous
                    && started.duration_since(emitted) >= STILL_INTERVAL
                {
                    sample.observe_again(focused_context(&session), at, started);
                    emitted = started;
                    emit(Event::Frame(sample.frame.clone()));
                }
                wait_until(stop, started + active);
                continue;
            }
            Ok(Some(pixels)) => {
                let focus = focused_context(&session);
                capture(previous.as_ref(), pixels, focus, at, started)
            }
            Err(error) => Err(error),
        };
        let wait = match sampled {
            Ok(sample) => {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                emitted = started;
                emit(Event::Frame(sample.frame.clone()));
                let interval = if streaming {
                    active
                } else {
                    sample.interval(started, active)
                };
                previous = Some(sample);
                interval
            }
            Err(error) => {
                previous = None;
                emit(Event::Error(error.to_string()));
                if error.code == super::desktop::error::ErrorCode::PermissionDenied {
                    shared::wait_for_restart(stop);
                    return;
                }
                RETRY_AFTER
            }
        };
        wait_until(stop, started + wait);
    }
}

/// Keep only the last capped image. Exact equality, not thumbnail similarity,
/// is required to reuse the JPEG: even a single changed glyph matters here.
struct ReplaySample {
    pixels: image::RgbaImage,
    frame: Frame,
    last_change: Instant,
}

impl ReplaySample {
    fn interval(&self, started: Instant, active: Duration) -> Duration {
        if started.duration_since(self.last_change) >= Duration::from_secs(3) {
            active.max(STILL_INTERVAL)
        } else {
            active
        }
    }

    /// Record that the same picture is still on screen.
    fn observe_again(&mut self, focus: FocusContext, at: SystemTime, started: Instant) {
        if self.frame.focus != focus {
            self.last_change = started;
        }
        self.frame.focus = focus;
        self.frame.at = at;
    }
}

fn capture(
    previous: Option<&ReplaySample>,
    pixels: image::RgbaImage,
    focus: FocusContext,
    at: SystemTime,
    started: Instant,
) -> Result<ReplaySample, super::desktop::DesktopError> {
    let mut last_change = started;
    let mut frame = if let Some(old) = previous.filter(|old| old.pixels == pixels) {
        if old.frame.focus == focus {
            last_change = old.last_change;
        }
        let mut frame = old.frame.clone();
        frame.at = at;
        frame
    } else {
        Frame::encode(at, &pixels).map_err(super::desktop::DesktopError::capture_failed)?
    };
    frame.focus = focus;
    Ok(ReplaySample {
        pixels,
        frame,
        last_change,
    })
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
