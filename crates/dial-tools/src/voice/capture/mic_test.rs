//! Microphone test: open the configured microphone, report levels, keep nothing.
//!
//! Audio goes through the same volume, noise suppression and speech detection as real input, so
//! the meter shows what those settings do. Nothing is recorded, transcribed or sent.
use super::{Capture, Chunk, denoise::Denoiser};
use crate::config::voice::SttConfig;
use crate::voice::{
    dictation::LEVEL_INTERVAL,
    endpointer::{Endpointer, EndpointerConfig},
    wav,
};
use anyhow::{Result, bail};
use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

/// Longest test, even while a client keeps reading it.
const LIMIT: Duration = Duration::from_secs(120);
/// A client that stops reading (closed settings, crashed window) releases the microphone.
const UNREAD: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// Loudest RMS since the previous reading, after volume and noise suppression.
    pub rms: f32,
    /// The level sound must exceed in this room, at this sensitivity, to start counting as speech.
    pub threshold: f32,
    pub speech: bool,
}

/// What a client sees when it reads the test.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// The microphone is open, or opening while `source` is unset.
    pub running: bool,
    pub source: Option<String>,
    pub reading: Option<Reading>,
    pub problem: Option<String>,
}

struct Shared {
    status: Status,
    read_at: Instant,
}

/// A running test. Dropping it closes the microphone.
pub struct MicTest {
    config: SttConfig,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
}

impl MicTest {
    pub fn start(config: SttConfig) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared {
            status: Status {
                running: true,
                ..Default::default()
            },
            read_at: Instant::now(),
        }));
        let (thread_config, thread_stop, thread_shared) =
            (config.clone(), stop.clone(), shared.clone());
        std::thread::spawn(move || {
            let result = run(&thread_config, &thread_stop, &thread_shared);
            let mut shared = lock(&thread_shared);
            shared.status.running = false;
            shared.status.reading = None;
            shared.status.problem = result.err().map(|error| format!("{error:#}"));
        });
        Self {
            config,
            stop,
            shared,
        }
    }

    /// The latest state. Reading keeps the test alive, and restarts it when settings changed.
    pub fn read(&mut self, saved: &SttConfig) -> Status {
        let status = {
            let mut shared = lock(&self.shared);
            shared.read_at = Instant::now();
            shared.status.clone()
        };
        if status.running && *saved != self.config {
            *self = Self::start(saved.clone());
            // Keep the meter on screen while the microphone reopens.
            lock(&self.shared).status.source = status.source.clone();
        }
        status
    }
}

impl Drop for MicTest {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|p| p.into_inner())
}

fn run(config: &SttConfig, stop: &AtomicBool, shared: &Mutex<Shared>) -> Result<()> {
    let (capture, rx) = Capture::start(config, stop)?;
    lock(shared).status.source = Some(capture.source().to_owned());
    let started = Instant::now();
    meter(
        config,
        &rx,
        || {
            !stop.load(Ordering::SeqCst)
                && started.elapsed() < LIMIT
                && lock(shared).read_at.elapsed() < UNREAD
        },
        |reading| lock(shared).status.reading = Some(reading),
    )
}

fn meter(
    config: &SttConfig,
    rx: &Receiver<Chunk>,
    keep_going: impl Fn() -> bool,
    mut reading: impl FnMut(Reading),
) -> Result<()> {
    let mut denoiser = config.noise_suppression.then(Denoiser::new);
    let mut endpointer =
        Endpointer::live(EndpointerConfig::default().scaled(config.speech_threshold_scale()));
    let mut reported = Instant::now();
    let mut last_audio = reported;
    let (mut loudest, mut speech) = (0f32, false);
    while keep_going() {
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(Ok(chunk)) => {
                last_audio = Instant::now();
                let samples = match &mut denoiser {
                    Some(denoiser) => denoiser.process(&chunk.samples),
                    None => chunk.samples,
                };
                loudest = loudest.max(wav::rms(&samples));
                endpointer.push(&samples);
                speech |= endpointer.recently_voiced();
            }
            Ok(Err(error)) => bail!("microphone capture failed: {error}"),
            Err(RecvTimeoutError::Disconnected) => bail!("the microphone closed"),
            Err(RecvTimeoutError::Timeout) if last_audio.elapsed() > Duration::from_secs(5) => {
                bail!("no audio arrived; check the input device and microphone permission")
            }
            Err(RecvTimeoutError::Timeout) => continue,
        }
        if reported.elapsed() >= LEVEL_INTERVAL {
            reading(Reading {
                rms: std::mem::take(&mut loudest),
                threshold: endpointer.onset_threshold(),
                speech: std::mem::take(&mut speech),
            });
            reported = Instant::now();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
