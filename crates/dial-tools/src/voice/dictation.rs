//! Bounded microphone recording for held and automatically submitted dictation.
use super::{
    VoiceEnv,
    capture::{Capture, Chunk, denoise::Denoiser},
    endpointer::{Endpointer, EndpointerConfig, EndpointerEvent},
    stt::{self, SttBackend},
    turn::{self, Decision},
};
use anyhow::{Result, ensure};
use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    },
    time::{Duration, Instant},
};

/// Silence proposes a local turn check. Held keys end on release or at the hard cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndRule {
    Silence,
    /// Unprovisioned toggle: only a second press may submit, never the cap.
    PressAgain,
    Manual,
}

/// Record until semantic completion. Reaching the cap without completion discards the turn.
/// `finish` ends the recording early and transcribes what was heard; `abort` discards it.
pub fn record_and_transcribe(
    env: &VoiceEnv,
    finish: &Arc<AtomicBool>,
    abort: &Arc<AtomicBool>,
) -> Result<String> {
    let end = if turn::installed(env) {
        EndRule::Silence
    } else {
        EndRule::PressAgain
    };
    record(env, finish, abort, end, &mut |_| {})
}

/// [`record_and_transcribe`], reporting the microphone level while it records.
pub fn record_with_level(
    env: &VoiceEnv,
    finish: &Arc<AtomicBool>,
    abort: &Arc<AtomicBool>,
    level: &mut dyn FnMut(Level),
) -> Result<String> {
    record(env, finish, abort, EndRule::Silence, level)
}

/// Record until `finish` is set (the key was released) or the hard cap, transcribing segments.
/// `abort` discards the recording: capture stops, transcription in flight is cancelled, and no
/// partial text is returned.
pub fn record_held(
    env: &VoiceEnv,
    finish: &Arc<AtomicBool>,
    abort: &Arc<AtomicBool>,
) -> Result<String> {
    record(env, finish, abort, EndRule::Manual, &mut |_| {})
}

/// The microphone while recording, reported at most every [`LEVEL_INTERVAL`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// Loudest RMS since the previous report (0 is silence; speech is roughly 0.02 to 0.3).
    pub rms: f32,
    /// An utterance is being recorded.
    pub speech: bool,
}

pub const LEVEL_INTERVAL: Duration = Duration::from_millis(100);

/// Collects segment transcriptions. A failed segment does not discard the others: it is kept as
/// the first failure and returned only if no segment produced text. Cancellation still aborts.
#[derive(Default)]
struct Segments {
    texts: Vec<String>,
    first_failure: Option<anyhow::Error>,
    attempted: usize,
}

impl Segments {
    fn add(
        &mut self,
        env: &VoiceEnv,
        backend: &SttBackend,
        segment: &[f32],
        abort: &Arc<AtomicBool>,
    ) -> Result<()> {
        self.attempted += 1;
        match stt::transcribe(env, backend, segment, abort) {
            Ok(text) => {
                if !text.trim().is_empty() {
                    self.texts.push(text.trim().to_owned());
                }
                Ok(())
            }
            Err(error) if abort.load(Ordering::SeqCst) => Err(error),
            Err(error) => {
                self.first_failure.get_or_insert(error);
                Ok(())
            }
        }
    }

    fn finish(self, sample_count: usize, min_speech_ms: u32, source: &str) -> Result<String> {
        ensure!(
            sample_count > 0,
            "no microphone audio received from {source}; hold the speech key while speaking and check microphone permission and the input device"
        );
        ensure!(
            sample_count as u64 * 1000 >= u64::from(min_speech_ms) * 16_000,
            "recording from {source} was too short; hold the speech key while speaking"
        );
        ensure!(
            self.attempted > 0,
            "no speech detected in audio from {source}; check the input device and microphone level"
        );
        if self.texts.is_empty()
            && let Some(error) = self.first_failure
        {
            return Err(error);
        }
        ensure!(
            !self.texts.is_empty(),
            "speech was detected, but the transcription backend returned no text"
        );
        Ok(self.texts.join(" "))
    }
}

fn record(
    env: &VoiceEnv,
    finish: &Arc<AtomicBool>,
    abort: &Arc<AtomicBool>,
    end: EndRule,
    level: &mut dyn FnMut(Level),
) -> Result<String> {
    let config = &env.voice.stt;
    ensure!(
        config.enabled,
        "speech recognition is disabled (set voice.stt.enabled = true)"
    );
    let backend = stt::resolve_backend(env)?;
    let (capture, rx) = Capture::start(config, abort)?;
    let source = capture.source().to_owned();
    record_capture(
        env,
        &backend,
        (capture, rx),
        &source,
        &[],
        finish,
        abort,
        end,
        level,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn record_capture(
    env: &VoiceEnv,
    backend: &SttBackend,
    (capture, rx): (Capture, Receiver<Chunk>),
    source: &str,
    pre_roll: &[f32],
    finish: &AtomicBool,
    abort: &Arc<AtomicBool>,
    end: EndRule,
    level: &mut dyn FnMut(Level),
) -> Result<String> {
    let detector = turn::Detector::new(env);
    capture_until_end(
        env,
        rx,
        || capture.stop(),
        source,
        pre_roll,
        finish,
        abort,
        end,
        level,
        |pieces, cancel| {
            let decision = detector.evaluate(pieces, cancel)?;
            if matches!(decision, Decision::Hold | Decision::Noise) {
                return Ok((decision, String::new()));
            }
            ensure!(!cancel.load(Ordering::SeqCst), "speech input was cancelled");
            let text = super::listener::transcribe(pieces, |piece| {
                stt::transcribe(env, backend, piece, cancel)
            })
            .map_err(anyhow::Error::msg)?;
            // Sound the audio model was unsure of may hold no words at all.
            if text.trim().is_empty() && decision == Decision::Unsure {
                return Ok((Decision::Hold, text));
            }
            ensure!(
                !text.trim().is_empty(),
                "transcription backend returned no text"
            );
            Ok((detector.confirm(&text, decision, cancel)?, text))
        },
        backend,
    )
}

// One model/STT worker at a time. Cancel on resumed speech and every exit (including
// capture errors), without changing the caller's abort flag for a replacement turn.
struct Candidate<'a> {
    revision: u64,
    cancel: Arc<AtomicBool>,
    worker: std::thread::ScopedJoinHandle<'a, Result<(Decision, String)>>,
}

impl<'a> Candidate<'a> {
    fn start<'env: 'a>(
        scope: &'a std::thread::Scope<'a, 'env>,
        endpoint: &Endpointer,
        pending: &[Vec<f32>],
        check: &'a (impl Fn(&[Vec<f32>], &Arc<AtomicBool>) -> Result<(Decision, String)> + Sync),
    ) -> Self {
        let mut pieces = pending.to_vec();
        let tail = endpoint.candidate();
        if !tail.is_empty() {
            pieces.push(tail);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        Self {
            revision: endpoint.revision(),
            cancel,
            worker: scope.spawn(move || check(&pieces, &token)),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn capture_until_end(
    env: &VoiceEnv,
    rx: Receiver<Chunk>,
    stop: impl FnOnce(),
    source: &str,
    pre_roll: &[f32],
    finish: &AtomicBool,
    abort: &Arc<AtomicBool>,
    end: EndRule,
    level: &mut dyn FnMut(Level),
    check: impl Fn(&[Vec<f32>], &Arc<AtomicBool>) -> Result<(Decision, String)> + Sync,
    backend: &SttBackend,
) -> Result<String> {
    let config = &env.voice.stt;
    let cfg = EndpointerConfig {
        // The monitor has already confirmed onset and measured it against playback.
        // Calibrating again on this buffer could mistake the first word for room noise.
        calibrate_ms: if pre_roll.is_empty() {
            EndpointerConfig::default().calibrate_ms
        } else {
            0
        },
        end_silence_ms: config.end_silence_ms.clamp(100, 5000),
        min_speech_ms: config.min_speech_ms.clamp(50, 5000),
        ..EndpointerConfig::default().scaled(config.speech_threshold_scale())
    };
    let mut denoiser = config.noise_suppression.then(Denoiser::new);
    let automatic = end == EndRule::Silence;
    let mut endpointer = if automatic {
        let mut live = Endpointer::live(cfg);
        live.defer_endpoint();
        live
    } else {
        Endpointer::new(cfg)
    };
    let max_secs = config.max_recording_secs.clamp(1, 600);
    let deadline = Instant::now() + Duration::from_secs(max_secs);
    let sample_limit = max_secs as usize * super::wav::SAMPLE_RATE as usize;
    let pre_roll = &pre_roll[..pre_roll.len().min(sample_limit)];
    let mut pending = endpointer
        .push(pre_roll)
        .into_iter()
        .map(|event| {
            let EndpointerEvent::Segment(segment) = event;
            segment
        })
        .collect::<Vec<_>>();
    let mut completed = None;
    let mut sample_count = pre_roll.len();
    let mut loudest = 0f32;
    let mut reported = Instant::now();
    std::thread::scope(|scope| -> Result<()> {
        let mut active: Option<Candidate<'_>> = None;
        let mut checked = None;
        // Revision the models held, and the silence after which it is sent anyway.
        let mut held = None;
        let check = &check;
        let outcome = loop {
            if finish.load(Ordering::SeqCst) || abort.load(Ordering::SeqCst) {
                break Ok(());
            }
            if sample_count >= sample_limit || Instant::now() >= deadline {
                if end != EndRule::Manual {
                    break Err(anyhow::anyhow!(
                        "recording limit reached before turn completion"
                    ));
                }
                break Ok(());
            }
            let revision = endpointer.revision();
            if let Some(job) = &active
                && job.revision != revision
            {
                job.cancel.store(true, Ordering::SeqCst);
            }
            // Consume queued audio before trusting a result, including continuations
            // that arrived during a slow transcription or in the same microphone read.
            let chunk = match rx.try_recv() {
                Ok(chunk) => Ok(chunk),
                Err(TryRecvError::Disconnected) => Err(RecvTimeoutError::Disconnected),
                Err(TryRecvError::Empty) => {
                    if active.as_ref().is_some_and(|job| job.worker.is_finished())
                        && !endpointer.pending_voice()
                        && let Some(job) = active.take()
                    {
                        let result = job.worker.join();
                        if job.revision == revision {
                            match result {
                                Ok(Ok((Decision::Complete, text))) => {
                                    completed = Some((revision, text));
                                    break Ok(());
                                }
                                Ok(Ok((Decision::Hold | Decision::Unsure, text))) => {
                                    let finished = turn::finished_sentence(&text);
                                    held = Some((revision, endpointer.hold_ms(finished)));
                                }
                                Ok(Ok((Decision::Noise, _))) => {
                                    pending.clear();
                                    endpointer.finish_at_limit();
                                }
                                Ok(Err(error)) => break Err(error),
                                Err(_) => break Err(anyhow::anyhow!("turn check failed")),
                            }
                        }
                    }
                    if active.is_none()
                        && held
                            .is_some_and(|(at, ms)| at == revision && endpointer.pause_ms() >= ms)
                        && !endpointer.pending_voice()
                    {
                        // Same ending as a second press: transcribe what was heard.
                        break Ok(());
                    }
                    if automatic
                        && active.is_none()
                        && checked != Some(revision)
                        && endpointer.confirmed()
                        && endpointer.pause_ms() >= cfg.end_silence_ms
                        && !endpointer.pending_voice()
                    {
                        active = Some(Candidate::start(scope, &endpointer, &pending, check));
                        checked = Some(revision);
                    }
                    rx.recv_timeout(Duration::from_millis(40))
                }
            };
            match chunk {
                Ok(Ok(chunk)) => {
                    let samples =
                        &chunk.samples[..chunk.samples.len().min(sample_limit - sample_count)];
                    sample_count += samples.len();
                    loudest = loudest.max(super::wav::rms(samples));
                    for EndpointerEvent::Segment(segment) in
                        endpointer.push(&denoise(&mut denoiser, samples))
                    {
                        pending.push(segment);
                    }
                    if reported.elapsed() >= LEVEL_INTERVAL {
                        level(Level {
                            rms: std::mem::take(&mut loudest),
                            speech: endpointer.in_speech(),
                        });
                        reported = Instant::now();
                    }
                }
                Ok(Err(error)) => break Err(anyhow::anyhow!("microphone capture failed: {error}")),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) if end != EndRule::Manual => {
                    break Err(anyhow::anyhow!(
                        "microphone disconnected before turn completion"
                    ));
                }
                Err(RecvTimeoutError::Disconnected) => break Ok(()),
            }
        };
        if let Some(job) = &active {
            job.cancel.store(true, Ordering::SeqCst);
        }
        outcome?;
        stop_and_drain(&rx, stop, abort, |chunk| {
            if sample_count == sample_limit {
                return Ok(());
            }
            let samples = chunk
                .map_err(|error| anyhow::anyhow!("microphone capture failed: {error}"))?
                .samples;
            let samples = &samples[..samples.len().min(sample_limit - sample_count)];
            sample_count += samples.len();
            for event in endpointer.push(&denoise(&mut denoiser, samples)) {
                let EndpointerEvent::Segment(segment) = event;
                pending.push(segment);
            }
            Ok(())
        })
    })?;
    ensure!(!abort.load(Ordering::SeqCst), "speech input was cancelled");
    if let Some((revision, text)) = completed {
        ensure!(
            sample_count < sample_limit && Instant::now() < deadline,
            "recording limit reached before turn completion"
        );
        ensure!(
            revision == endpointer.revision() && !endpointer.pending_voice(),
            "speech resumed while closing the microphone; turn discarded"
        );
        return Ok(text);
    }
    if let Some(denoiser) = &mut denoiser {
        for EndpointerEvent::Segment(segment) in endpointer.push(&denoiser.finish()) {
            pending.push(segment);
        }
    }
    if endpointer.in_speech() {
        // Finishing only ends recording: trailing speech is still transcribed, not aborted.
        for event in endpointer.flush() {
            let EndpointerEvent::Segment(segment) = event;
            pending.push(segment);
        }
    }
    let mut segments = Segments::default();
    for segment in pending {
        ensure!(!abort.load(Ordering::SeqCst), "speech input was cancelled");
        segments.add(env, backend, &segment, abort)?;
    }
    ensure!(!abort.load(Ordering::SeqCst), "speech input was cancelled");
    segments.finish(sample_count, config.min_speech_ms.clamp(50, 5000), source)
}

fn denoise<'a>(denoiser: &mut Option<Denoiser>, samples: &'a [f32]) -> Cow<'a, [f32]> {
    match denoiser {
        Some(denoiser) => denoiser.process(samples).into(),
        None => samples.into(),
    }
}

/// Stop and join the producer before draining, retaining chunks queued during shutdown as well.
fn stop_and_drain(
    rx: &Receiver<Chunk>,
    stop: impl FnOnce(),
    abort: &AtomicBool,
    mut consume: impl FnMut(Chunk) -> Result<()>,
) -> Result<()> {
    stop();
    for chunk in rx.try_iter() {
        ensure!(!abort.load(Ordering::SeqCst), "speech input was cancelled");
        consume(chunk)?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests;
