//! Microphone capture delivering 16 kHz mono float samples.
//!
//! Native capture (`cpal`, CoreAudio) is compiled in with the `voice` feature on macOS. Every
//! platform can also read an installed recorder program that writes raw signed 16-bit
//! little-endian 16 kHz mono PCM to stdout; the first installed one is used.

pub(super) mod denoise;
pub mod mic_test;

use crate::config::voice::{CaptureChoice, SttConfig};
use crate::voice::process::{self, CommandSpec};
use crate::voice::wav;
use anyhow::{Result, bail};
use std::{
    io::Read,
    path::Path,
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// One message from a running capture: samples, or a terminal error.
pub type Chunk = Result<Captured, String>;

pub struct Captured {
    pub samples: Vec<f32>,
    /// When the producer received the end of this chunk, before listener queueing.
    pub at: Instant,
}

impl Captured {
    pub(super) fn new(samples: Vec<f32>) -> Self {
        Self {
            samples,
            at: Instant::now(),
        }
    }
}

// A stalled listener must not grow a recording indefinitely. Never block an audio
// callback or silently join speech across dropped audio. Only the owner thread
// retries delivery of a terminal error, and shutdown can always interrupt it.
const COMMAND_CHUNKS: usize = 128; // at most 12.8 seconds at 100 ms/read
const OVERFLOW: &str = "microphone queue overflow: listener fell behind";

/// Deliver samples at the configured input volume. The gain stays linear (no clipping here), so
/// the live listener can still match and subtract our own playback.
fn enqueue(
    tx: &mpsc::SyncSender<Chunk>,
    mut samples: Vec<f32>,
    gain: f32,
) -> Result<(), mpsc::TrySendError<Chunk>> {
    if samples.is_empty() {
        return Ok(());
    }
    if gain != 1.0 {
        for sample in &mut samples {
            *sample *= gain;
        }
    }
    tx.try_send(Ok(Captured::new(samples)))
}

fn terminal(tx: &mpsc::SyncSender<Chunk>, stop: &AtomicBool, error: String) {
    let mut message = Err(error);
    while !stop.load(Ordering::Acquire) {
        match tx.try_send(message) {
            Err(mpsc::TrySendError::Full(pending)) => message = pending,
            _ => return,
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(all(feature = "voice", any(target_os = "macos", windows)))]
enum NativeEvent {
    Stop,
    Overflow,
    Failed(String),
}

/// A running microphone capture. Dropping it stops the capture.
pub struct Capture {
    stop: Arc<AtomicBool>,
    #[cfg(all(feature = "voice", any(target_os = "macos", windows)))]
    native_events: Option<mpsc::SyncSender<NativeEvent>>,
    child: Arc<Mutex<Option<Child>>>,
    thread: Option<thread::JoinHandle<()>>,
    source: String,
}

impl Capture {
    /// Start capturing; chunks of 16 kHz mono samples arrive on the returned receiver. `cancel`
    /// aborts a native start that is still waiting for the microphone.
    pub fn start(
        config: &SttConfig,
        cancel: &AtomicBool,
    ) -> Result<(Capture, mpsc::Receiver<Chunk>)> {
        Self::start_live(config, cancel, false)
    }

    /// Only a foreground live listener should follow a changed system default.
    pub(super) fn start_live(
        config: &SttConfig,
        cancel: &AtomicBool,
        follow_default: bool,
    ) -> Result<(Capture, mpsc::Receiver<Chunk>)> {
        let native = || {
            native::start(
                &config.input_device,
                config.input_gain(),
                cancel,
                follow_default && config.input_device.trim().is_empty(),
            )
        };
        match config.capture {
            CaptureChoice::Native => native(),
            CaptureChoice::Command => Self::start_command(config),
            CaptureChoice::Auto => {
                if native::AVAILABLE
                    && !config.input_device.trim().is_empty()
                    && config.capture_command.is_empty()
                {
                    return native();
                }
                if config.capture_command.is_empty() && native::AVAILABLE {
                    match native() {
                        Ok(started) => return Ok(started),
                        Err(native_error) => {
                            return Self::start_command(config).map_err(|command_error| {
                                anyhow::anyhow!(
                                    "native capture failed ({native_error:#}); {command_error:#}"
                                )
                            });
                        }
                    }
                }
                Self::start_command(config)
            }
        }
    }

    /// Human-readable name of the capture source, for status messages.
    pub fn source(&self) -> &str {
        &self.source
    }

    fn start_command(config: &SttConfig) -> Result<(Capture, mpsc::Receiver<Chunk>)> {
        let spec = recorder(config)?;
        let mut command = spec.command();
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = crate::platform::process::spawn_group(&mut command)
            .map_err(|e| anyhow::anyhow!("starting recorder {}: {e}", spec.program.display()))?;
        // Recorder diagnostics go to a bounded tail so a failure can report why it stopped.
        const STDERR_TAIL: usize = 2048;
        let stderr_tail = Arc::new(Mutex::new(Vec::<u8>::new()));
        let (stderr_done_tx, stderr_done) = mpsc::channel::<()>();
        let mut stderr = child.stderr.take().expect("piped stderr");
        let tail_sink = stderr_tail.clone();
        thread::spawn(move || {
            let mut chunk = [0u8; 1024];
            loop {
                match stderr.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Ok(mut tail) = tail_sink.lock() {
                            tail.extend_from_slice(&chunk[..n]);
                            let excess = tail.len().saturating_sub(STDERR_TAIL);
                            tail.drain(..excess);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = stderr_done_tx.send(());
        });
        let mut stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::sync_channel(COMMAND_CHUNKS);
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(Some(child)));
        let thread_stop = stop.clone();
        let thread_child = child.clone();
        let source = spec.program.display().to_string();
        let name = source.clone();
        let gain = config.input_gain();
        let thread = thread::spawn(move || {
            // 100 ms of 16 kHz 16-bit audio per read.
            let mut buf = vec![0u8; 3200];
            let mut carry: Option<u8> = None;
            let mut samples = Vec::with_capacity(1600);
            let mut received = false;
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        received = true;
                        samples.clear();
                        let bytes = &buf[..n];
                        let rest = match carry.take() {
                            Some(first) => {
                                let mut joined = Vec::with_capacity(n + 1);
                                joined.push(first);
                                joined.extend_from_slice(bytes);
                                wav::pcm16le_into(&joined, &mut samples)
                            }
                            None => wav::pcm16le_into(bytes, &mut samples),
                        };
                        carry = rest;
                        if let Err(error) = enqueue(&tx, samples.clone(), gain) {
                            if matches!(error, mpsc::TrySendError::Full(_)) {
                                terminal(&tx, &thread_stop, OVERFLOW.into());
                            }
                            return;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        terminal(&tx, &thread_stop, format!("reading from {name}: {error}"));
                        return;
                    }
                }
            }
            if !thread_stop.load(Ordering::SeqCst) {
                // Give stderr a moment to drain so its tail can explain the failure.
                let _ = stderr_done.recv_timeout(Duration::from_millis(250));
                let status = thread_child
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.as_mut().and_then(|c| c.try_wait().ok().flatten()));
                let detail = status.map(|s| format!(" ({s})")).unwrap_or_default();
                let hint = if received {
                    ""
                } else {
                    "; check microphone permission and the input device"
                };
                let tail = stderr_tail
                    .lock()
                    .map(|t| String::from_utf8_lossy(&t).trim().to_owned())
                    .unwrap_or_default();
                let tail_note = if tail.is_empty() {
                    String::new()
                } else {
                    format!(": {tail}")
                };
                terminal(
                    &tx,
                    &thread_stop,
                    format!("recorder {name} stopped{detail}{hint}{tail_note}"),
                );
            }
        });
        Ok((
            Capture {
                stop,
                #[cfg(all(feature = "voice", any(target_os = "macos", windows)))]
                native_events: None,
                child,
                thread: Some(thread),
                source,
            },
            rx,
        ))
    }

    /// Stop capturing. Samples already sent stay in the receiver.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        #[cfg(all(feature = "voice", any(target_os = "macos", windows)))]
        if let Some(events) = self.native_events.take() {
            let _ = events.try_send(NativeEvent::Stop);
        }
        if let Ok(mut slot) = self.child.lock()
            && let Some(mut child) = slot.take()
        {
            process::kill(&mut child);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The recorder command: the configured one, or the first installed candidate.
fn recorder(config: &SttConfig) -> Result<CommandSpec> {
    if let Some((program, args)) = config.capture_command.split_first() {
        let resolved = process::which(Path::new(program))
            .ok_or_else(|| anyhow::anyhow!("capture command {program:?} is not installed"))?;
        let mut spec = CommandSpec::new(resolved);
        for arg in args {
            spec = spec.arg(arg);
        }
        return Ok(spec);
    }
    let device = config.input_device.trim();
    let candidates = recorder_candidates_for(std::env::consts::OS, device);
    if !device.is_empty() && candidates.is_empty() {
        bail!("A named microphone needs native capture or an explicit capture command");
    }
    for candidate in candidates {
        let resolved = process::which(&candidate.program).or_else(|| {
            let user_dir = crate::config::types::default_user_dir();
            crate::setup::deps::managed_media_program(candidate.program.to_str()?, &user_dir)
        });
        if let Some(resolved) = resolved {
            return Ok(CommandSpec {
                program: resolved,
                args: candidate.args,
            });
        }
    }
    let hint = if !native::AVAILABLE && cfg!(any(target_os = "macos", windows)) {
        " (this build has no native capture: rebuild with `--features voice`)"
    } else {
        ""
    };
    let microphone = if device.is_empty() {
        "microphone"
    } else {
        "named microphone"
    };
    bail!(
        "no {microphone} recorder found{hint}; install one of {} or set voice.stt.capture_command",
        recorder_candidates_for(std::env::consts::OS, device)
            .iter()
            .map(|c| c.program.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Recorder programs tried in order on `os`, each writing raw s16le 16 kHz mono PCM to stdout.
pub fn recorder_candidates(os: &str) -> Vec<CommandSpec> {
    recorder_candidates_for(os, "")
}

/// Like [`recorder_candidates`], targeting `input_device` when non-empty on platforms whose CLI
/// recorders accept an explicit device name (Linux `arecord`, `parecord`, `ffmpeg`).
pub fn recorder_candidates_for(os: &str, input_device: &str) -> Vec<CommandSpec> {
    let device = input_device.trim();
    let sox = CommandSpec::new("sox")
        .arg("-q")
        .arg("-d")
        .arg("-t")
        .arg("raw")
        .arg("-r")
        .arg("16000")
        .arg("-c")
        .arg("1")
        .arg("-b")
        .arg("16")
        .arg("-e")
        .arg("signed-integer")
        .arg("-L")
        .arg("-");
    let ffmpeg = |format: &str, input: &str| {
        CommandSpec::new("ffmpeg")
            .arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-nostdin")
            .arg("-f")
            .arg(format)
            .arg("-i")
            .arg(input)
            .arg("-ac")
            .arg("1")
            .arg("-ar")
            .arg("16000")
            .arg("-f")
            .arg("s16le")
            .arg("-")
    };
    match os {
        "macos" => {
            if !device.is_empty() {
                return Vec::new();
            }
            vec![sox, ffmpeg("avfoundation", ":0")]
        }
        "windows" => {
            if !device.is_empty() {
                return Vec::new();
            }
            vec![sox]
        }
        _ => {
            let mut arecord = CommandSpec::new("arecord").arg("-q");
            if !device.is_empty() {
                arecord = arecord.arg("-D").arg(device);
            }
            arecord = arecord
                .arg("-t")
                .arg("raw")
                .arg("-f")
                .arg("S16_LE")
                .arg("-r")
                .arg("16000")
                .arg("-c")
                .arg("1");
            let mut parecord = CommandSpec::new("parecord")
                .arg("--raw")
                .arg("--rate=16000")
                .arg("--channels=1")
                .arg("--format=s16le");
            if !device.is_empty() {
                parecord = parecord.arg(format!("--device={device}"));
            }
            let ffmpeg_input = if device.is_empty() { "default" } else { device };
            let mut out = vec![arecord, parecord];
            if device.is_empty() {
                out.push(sox);
            }
            out.push(ffmpeg("pulse", ffmpeg_input));
            out
        }
    }
}

#[cfg(all(feature = "voice", any(target_os = "macos", windows)))]
mod native {
    use super::{Capture, Chunk, NativeEvent};
    use crate::voice::wav::{self, Resampler, SAMPLE_RATE};
    use anyhow::{Context, Result};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;

    pub const AVAILABLE: bool = true;

    struct Converter {
        channels: usize,
        resampler: Resampler,
        gain: f32,
        mono: Vec<f32>,
        tx: mpsc::SyncSender<Chunk>,
        events: Option<mpsc::SyncSender<NativeEvent>>,
    }

    impl Converter {
        fn push(&mut self, interleaved: &[f32]) {
            if self.events.is_none() {
                return;
            }
            self.mono.clear();
            wav::downmix_into(interleaved, self.channels, &mut self.mono);
            let mut out = Vec::with_capacity(self.mono.len());
            self.resampler.process(&self.mono, &mut out);
            if matches!(
                super::enqueue(&self.tx, out, self.gain),
                Err(mpsc::TrySendError::Full(_))
            ) && let Some(events) = self.events.take()
            {
                let _ = events.try_send(NativeEvent::Overflow);
            }
        }
    }

    /// The microphone named `wanted` (exact, else the only case-insensitive substring match),
    /// or the system default when `wanted` is blank.
    fn name_of(device: &cpal::Device) -> Option<String> {
        Some(device.description().ok()?.name().to_owned())
    }

    /// Whether an error reported by a running stream means it stopped delivering audio. cpal also
    /// reports glitches and automatic reroutes through the same callback.
    pub(super) fn ends_stream(kind: cpal::ErrorKind) -> bool {
        !matches!(
            kind,
            cpal::ErrorKind::Xrun
                | cpal::ErrorKind::DeviceChanged
                | cpal::ErrorKind::RealtimeDenied
        )
    }

    fn input_device(host: &cpal::Host, wanted: &str) -> Result<cpal::Device> {
        let wanted = wanted.trim();
        if wanted.is_empty() {
            return host
                .default_input_device()
                .context("no default microphone; check System Settings > Sound > Input");
        }
        let devices: Vec<(String, cpal::Device)> = host
            .input_devices()
            .context("listing microphones")?
            .map(|device| (name_of(&device).unwrap_or_default(), device))
            .collect();
        let names: Vec<String> = devices.iter().map(|(name, _)| name.clone()).collect();
        let index = super::pick_device(&names, wanted).with_context(|| {
            format!(
                "no microphone matches voice.stt.input_device = {wanted:?}; available: {}",
                names.join(", ")
            )
        })?;
        Ok(devices.into_iter().nth(index).expect("index from names").1)
    }

    // Wait for a terminal event, not a 20 ms heartbeat. Only a listener following
    // the default input needs a timer, to notice device changes without callbacks.
    pub(super) fn wait_for_event(
        events: &mpsc::Receiver<NativeEvent>,
        watched: Option<&str>,
    ) -> Option<String> {
        let event = if let Some(opened) = watched {
            loop {
                match events.recv_timeout(Duration::from_secs(3)) {
                    Ok(event) => break event,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(current) = cpal::default_host()
                            .default_input_device()
                            .and_then(|device| name_of(&device))
                            && current != opened
                        {
                            return Some("default microphone changed".into());
                        }
                    }
                }
            }
        } else {
            events.recv().ok()?
        };
        match event {
            NativeEvent::Stop => None,
            NativeEvent::Overflow => Some(super::OVERFLOW.into()),
            NativeEvent::Failed(error) => Some(error),
        }
    }

    pub fn start(
        device_name: &str,
        gain: f32,
        cancel: &AtomicBool,
        follow_default: bool,
    ) -> Result<(Capture, mpsc::Receiver<Chunk>)> {
        let wanted = device_name.to_owned();
        // Native callbacks are typically much shorter than recorder reads.
        let (tx, rx) = mpsc::sync_channel(1024);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<String>>();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let (events, incoming) = mpsc::sync_channel(1);
        let failure = events.clone();
        // cpal streams are not Send on every platform: build, run and drop on one thread.
        let thread = std::thread::spawn(move || {
            let mut watched = None;
            let stream = (|| -> Result<(cpal::Stream, String)> {
                let host = cpal::default_host();
                let device = input_device(&host, &wanted)?;
                let name = name_of(&device);
                if follow_default {
                    watched = name.clone();
                }
                let name = name.unwrap_or_else(|| "microphone".into());
                let supported = device
                    .default_input_config()
                    .context("reading the microphone's input format")?;
                let format = supported.sample_format();
                let config: cpal::StreamConfig = supported.into();
                let overflow = failure.clone();
                let make = |tx: mpsc::SyncSender<Chunk>| Converter {
                    channels: config.channels.max(1) as usize,
                    resampler: Resampler::new(config.sample_rate, SAMPLE_RATE),
                    gain,
                    mono: Vec::new(),
                    tx,
                    events: Some(overflow.clone()),
                };
                let on_error = move |error: cpal::Error| {
                    if !ends_stream(error.kind()) {
                        return;
                    }
                    let _ = failure.try_send(NativeEvent::Failed(format!(
                        "microphone stream failed: {error}"
                    )));
                };
                let stream = match format {
                    cpal::SampleFormat::F32 => {
                        let mut convert = make(tx.clone());
                        device.build_input_stream(
                            config,
                            move |data: &[f32], _: &cpal::InputCallbackInfo| convert.push(data),
                            on_error,
                            None,
                        )
                    }
                    cpal::SampleFormat::I16 => {
                        let mut convert = make(tx.clone());
                        let mut scratch = Vec::new();
                        device.build_input_stream(
                            config,
                            move |data: &[i16], _: &cpal::InputCallbackInfo| {
                                scratch.clear();
                                scratch.extend(data.iter().map(|&s| s as f32 / 32768.0));
                                convert.push(&scratch);
                            },
                            on_error,
                            None,
                        )
                    }
                    cpal::SampleFormat::I32 => {
                        let mut convert = make(tx.clone());
                        let mut scratch = Vec::new();
                        device.build_input_stream(
                            config,
                            move |data: &[i32], _: &cpal::InputCallbackInfo| {
                                scratch.clear();
                                scratch.extend(
                                    data.iter().map(|&s| (s as f64 / 2_147_483_648.0) as f32),
                                );
                                convert.push(&scratch);
                            },
                            on_error,
                            None,
                        )
                    }
                    cpal::SampleFormat::U16 => {
                        let mut convert = make(tx.clone());
                        let mut scratch = Vec::new();
                        device.build_input_stream(
                            config,
                            move |data: &[u16], _: &cpal::InputCallbackInfo| {
                                scratch.clear();
                                scratch.extend(data.iter().map(|&s| (s as f32 - 32768.0) / 32768.0));
                                convert.push(&scratch);
                            },
                            on_error,
                            None,
                        )
                    }
                    other => anyhow::bail!("unsupported microphone sample format {other:?}"),
                }
                .context("opening the microphone (grant your terminal microphone access in System Settings > Privacy & Security)")?;
                stream.play().context("starting the microphone")?;
                Ok((stream, name))
            })();
            match stream {
                Ok((stream, name)) => {
                    let _ = ready_tx.send(Ok(name));
                    let Some(error) = wait_for_event(&incoming, watched.as_deref()) else {
                        return;
                    };
                    // Stop callbacks before signaling failure, even if the queue is full.
                    drop(stream);
                    super::terminal(&tx, &thread_stop, error);
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                }
            }
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let source = loop {
            if cancel.load(Ordering::SeqCst) {
                break Err(anyhow::anyhow!("microphone start cancelled"));
            }
            match ready_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(ready) => break ready,
                Err(mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() < deadline => {}
                Err(_) => {
                    break Err(anyhow::anyhow!(
                        "microphone did not start within 10 seconds"
                    ));
                }
            }
        };
        let source = match source {
            Ok(source) => source,
            Err(error) => {
                stop.store(true, Ordering::SeqCst);
                let _ = events.try_send(NativeEvent::Stop);
                let _ = thread.join();
                return Err(error);
            }
        };
        Ok((
            Capture {
                stop,
                native_events: Some(events),
                child: Arc::new(Mutex::new(None)),
                thread: Some(thread),
                source,
            },
            rx,
        ))
    }
}

#[cfg(not(all(feature = "voice", any(target_os = "macos", windows))))]
mod native {
    use super::{Capture, Chunk};
    use anyhow::Result;
    use std::sync::mpsc;

    pub const AVAILABLE: bool = false;

    pub fn start(
        _device: &str,
        _gain: f32,
        _cancel: &std::sync::atomic::AtomicBool,
        _follow_default: bool,
    ) -> Result<(Capture, mpsc::Receiver<Chunk>)> {
        anyhow::bail!(
            "native microphone capture requires a macOS or Windows build with the `voice` feature; set voice.stt.capture = \"command\" to use a recorder program"
        )
    }
}

/// The index of the device named `wanted`: an exact name, else the one name containing it
/// (ignoring case). `None` when nothing or several devices match.
#[cfg_attr(
    not(all(feature = "voice", any(target_os = "macos", windows))),
    allow(dead_code)
)]
fn pick_device(names: &[String], wanted: &str) -> Option<usize> {
    if let Some(exact) = names.iter().position(|name| name == wanted) {
        return Some(exact);
    }
    let wanted = wanted.to_lowercase();
    let mut matches = names
        .iter()
        .enumerate()
        .filter(|(_, name)| name.to_lowercase().contains(&wanted));
    match (matches.next(), matches.next()) {
        (Some((index, _)), None) => Some(index),
        _ => None,
    }
}

/// How long [`drain`] waits for the first chunk before returning.
#[cfg(test)]
pub const POLL: Duration = Duration::from_millis(40);

/// Collect every chunk currently queued (waiting up to [`POLL`] for the first). Returns the samples
/// and a terminal error if the capture failed.
#[cfg(test)]
pub fn drain(rx: &mpsc::Receiver<Chunk>, out: &mut Vec<f32>) -> Option<String> {
    let mut next = rx
        .recv_timeout(POLL)
        .map_err(|e| e == mpsc::RecvTimeoutError::Disconnected);
    loop {
        match next {
            Ok(Ok(chunk)) => out.extend_from_slice(&chunk.samples),
            Ok(Err(error)) => return Some(error),
            Err(true) => return Some("microphone capture ended".into()),
            Err(false) => return None,
        }
        next = rx
            .try_recv()
            .map_err(|e| e == mpsc::TryRecvError::Disconnected);
    }
}

#[cfg(test)]
mod tests;
