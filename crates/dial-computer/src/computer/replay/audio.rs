//! System audio for the screen replay: what the computer plays, never the microphone, delivered
//! to the replay buffer as 16 kHz mono 16-bit samples.
//!
//! - macOS 14+: the ScreenCaptureKit capture helper in its `audio` mode. It uses the same Screen
//!   Recording permission as the frames and never prompts (it checks first).
//! - Windows: WASAPI loopback on the default output device (through `cpal`).
//! - Linux: the default sink's monitor through `parec` (PulseAudio or PipeWire's Pulse server),
//!   then `pw-record` capturing the default sink. This works on X11 and Wayland alike.
//!
//! [`run`] blocks until `stop` is set or capture fails.

use std::sync::atomic::AtomicBool;

#[derive(Debug)]
pub(super) enum Failure {
    #[cfg(dial_desktop_macos)]
    Denied,
    Other(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

#[cfg(dial_desktop_macos)]
pub(super) fn run(stop: &AtomicBool, emit: &mut dyn FnMut(super::Event)) -> Result<(), Failure> {
    let (child, _directory) =
        crate::computer::desktop::macos_audio_helper().map_err(|error| error.to_string())?;
    process::pump(child, stop, "system audio capture", |samples| {
        emit(super::Event::Audio(samples.to_vec()))
    })
}

#[cfg(not(dial_desktop_macos))]
/// Capture system audio into the replay buffer until `stop` is set.
pub(super) fn run(stop: &AtomicBool, emit: &mut dyn FnMut(super::Event)) -> Result<(), Failure> {
    platform::run(stop, |samples| emit(super::Event::Audio(samples.to_vec()))).map_err(Into::into)
}

/// Read raw 16 kHz mono s16le PCM from a capture process into the buffer.
#[cfg(any(dial_desktop_macos, target_os = "linux"))]
mod process {
    use std::io::Read;
    use std::process::Child;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    pub(super) fn pump(
        mut child: Child,
        stop: &AtomicBool,
        name: &str,
        mut push: impl FnMut(&[i16]),
    ) -> Result<(), super::Failure> {
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("{name} has no output pipe"))?;
        let mut stderr = child.stderr.take();
        let child = Mutex::new(child);
        let finished = AtomicBool::new(false);
        let result = std::thread::scope(|scope| {
            // A silent source may deliver nothing; stop must not wait for the next read.
            scope.spawn(|| {
                while !finished.load(Ordering::Acquire) {
                    if stop.load(Ordering::Acquire) {
                        let _ = child.lock().map(|mut c| c.kill());
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
            let mut bytes = vec![0u8; 3200];
            let mut carry: Option<u8> = None;
            let mut samples = Vec::with_capacity(1600);
            let result = loop {
                match stdout.read(&mut bytes) {
                    Ok(0) => break Err(()),
                    Ok(n) => {
                        samples.clear();
                        let mut chunk = &bytes[..n];
                        if let Some(first) = carry.take() {
                            samples.push(i16::from_le_bytes([first, chunk[0]]));
                            chunk = &chunk[1..];
                        }
                        let (pairs, rest) = chunk.as_chunks::<2>();
                        samples.extend(pairs.iter().map(|&pair| i16::from_le_bytes(pair)));
                        carry = rest.first().copied();
                        push(&samples);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break Err(()),
                }
                if stop.load(Ordering::Acquire) {
                    break Ok(());
                }
            };
            finished.store(true, Ordering::Release);
            result
        });
        let status = {
            let mut child = child.lock().unwrap_or_else(|poison| poison.into_inner());
            if let Ok(Some(status)) = child.try_wait() {
                Some(status)
            } else {
                let _ = child.kill();
                child.wait().ok()
            }
        };
        if result.is_ok() || stop.load(Ordering::Acquire) {
            return Ok(());
        }
        #[cfg(dial_desktop_macos)]
        if status.is_some_and(|status| status.code() == Some(77)) {
            return Err(super::Failure::Denied);
        }
        let mut message = String::new();
        if let Some(stderr) = stderr.as_mut() {
            let _ = stderr.take(4096).read_to_string(&mut message);
        }
        let message = message.trim();
        Err(super::Failure::Other(match (message.is_empty(), status) {
            (false, _) => format!("{name}: {message}"),
            (true, Some(status)) => format!("{name} stopped ({status})"),
            (true, None) => format!("{name} stopped"),
        }))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::process::{Command, Stdio};
    use std::sync::atomic::AtomicBool;

    /// Recorders tried in order, each writing raw 16 kHz mono s16le to stdout.
    const RECORDERS: &[(&str, &[&str])] = &[
        (
            "parec",
            &[
                "--device=@DEFAULT_MONITOR@",
                "--raw",
                "--format=s16le",
                "--rate=16000",
                "--channels=1",
                "--latency-msec=200",
                "--client-name=Dial screen replay",
            ],
        ),
        (
            "pw-record",
            &[
                "-P",
                "stream.capture.sink=true",
                "--raw",
                "--format=s16",
                "--rate=16000",
                "--channels=1",
                "-",
            ],
        ),
    ];

    pub(super) fn run(stop: &AtomicBool, push: impl FnMut(&[i16])) -> Result<(), String> {
        let mut missing = Vec::new();
        for (program, args) in RECORDERS {
            let Ok(path) = which(program) else {
                missing.push(*program);
                continue;
            };
            let child = Command::new(path)
                .args(*args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|error| format!("could not start {program}: {error}"))?;
            return super::process::pump(child, stop, program, push)
                .map_err(|super::Failure::Other(message)| message);
        }
        Err(format!(
            "system audio needs PulseAudio or PipeWire tools; install {} (pulseaudio-utils or pipewire-bin)",
            missing.join(" or ")
        ))
    }

    fn which(program: &str) -> Result<std::path::PathBuf, ()> {
        std::env::var_os("PATH")
            .into_iter()
            .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
            .map(|dir| dir.join(program))
            .find(|candidate| candidate.is_file())
            .ok_or(())
    }
}

#[cfg(dial_desktop_windows)]
mod platform {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use dial_tools::voice::wav::{Resampler, downmix_into, to_i16};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use crate::tools::fs::system::screen;

    enum Event {
        Samples(Vec<f32>),
        Failed(String),
    }

    /// WASAPI loopback: an input stream built on an output device records what it plays.
    pub(super) fn run(stop: &AtomicBool, mut push: impl FnMut(&[i16])) -> Result<(), String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or("no audio output device to record")?;
        let config = device
            .default_output_config()
            .map_err(|error| format!("could not read the output format: {error}"))?;
        let channels = usize::from(config.channels().max(1));
        let rate = config.sample_rate();
        let (tx, rx) = mpsc::channel::<Event>();
        let failed = tx.clone();
        let on_error = move |error: cpal::Error| {
            // Glitches and automatic reroutes are reported here too; the stream keeps running.
            if matches!(
                error.kind(),
                cpal::ErrorKind::Xrun
                    | cpal::ErrorKind::DeviceChanged
                    | cpal::ErrorKind::RealtimeDenied
            ) {
                return;
            }
            let _ = failed.send(Event::Failed(error.to_string()));
        };
        let stream_config: cpal::StreamConfig = config.clone().into();
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                stream_config,
                move |data: &[f32], _: &_| {
                    let _ = tx.send(Event::Samples(data.to_vec()));
                },
                on_error,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                stream_config,
                move |data: &[i16], _: &_| {
                    let _ = tx.send(Event::Samples(
                        data.iter().map(|&s| f32::from(s) / 32768.0).collect(),
                    ));
                },
                on_error,
                None,
            ),
            format => return Err(format!("unsupported output sample format {format}")),
        }
        .map_err(|error| format!("could not record the output device: {error}"))?;
        stream
            .play()
            .map_err(|error| format!("could not start recording the output: {error}"))?;
        let mut resampler = Resampler::new(rate, screen::AUDIO_RATE);
        let (mut mono, mut resampled, mut out) = (Vec::new(), Vec::new(), Vec::new());
        while !stop.load(Ordering::Acquire) {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Event::Samples(data)) => {
                    mono.clear();
                    resampled.clear();
                    downmix_into(&data, channels, &mut mono);
                    resampler.process(&mono, &mut resampled);
                    out.clear();
                    out.extend(resampled.iter().map(|&s| to_i16(s)));
                    push(&out);
                }
                Ok(Event::Failed(error)) => return Err(error),
                // Loopback delivers nothing while nothing plays; the buffer fills the gap.
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("the output recording stopped".into());
                }
            }
        }
        Ok(())
    }
}

#[cfg(not(any(dial_desktop_macos, dial_desktop_windows, target_os = "linux")))]
mod platform {
    use std::sync::atomic::AtomicBool;

    pub(super) fn run(_: &AtomicBool, _: impl FnMut(&[i16])) -> Result<(), String> {
        Err("system audio capture is not available in this build".into())
    }
}

#[cfg(all(test, dial_desktop_macos))]
mod tests;
