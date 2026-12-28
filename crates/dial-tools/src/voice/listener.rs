//! One continuous microphone per live voice session: capture → echo gate → voice activity and
//! endpointing → transcription. The capture opens once and stays open until the owner stops
//! the listener (mute, stop, session end), so speech is never lost between turns, during a
//! turn, or while a reply plays. Every finished utterance is reported in order; deciding what
//! to do with it (send now or queue) belongs to the owner.
//!
//! Echo: match our playback waveform against microphone frames and subtract it before
//! either onset detection or transcription. The same gate covers the short playback tail.
use super::{
    VoiceEnv,
    barge_in::{BargeTrigger, FRAME, Onset, PlaybackEnvelope},
    capture::{Capture, denoise::Denoiser},
    dictation::{LEVEL_INTERVAL, Level},
    endpointer::{Endpointer, EndpointerConfig, EndpointerEvent},
    stt::{self, SttBackend},
    turn::{self, Decision},
    wav,
};
use crate::config::voice::{CaptureChoice, SttConfig};
use anyhow::{Result, ensure};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// Room echo outlasts the player process by a little; keep gating for this long after it ends.
const ECHO_TAIL: Duration = Duration::from_millis(250);
const RESIDUAL_GATE: f32 = 0.012;
const CAPTURE_STALL: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 5 });
/// Keep fragments together until speech is confirmed. Model checks don't
/// need this acoustic-only padding: they can hold without consuming audio.
const FRAGMENT_PAUSE_MS: u32 = 1800;

/// What the continuous listener reports. Utterance ids count up from one per listener and
/// arrive in order: `Hearing`, then `Heard`, then exactly one `Transcript` for each id.
#[derive(Debug, Clone, PartialEq)]
pub enum ListenEvent {
    /// System capture is unavailable; the session remains active and stoppable.
    Recovering { attempt: u8 },
    /// The microphone delivered its first samples. `talk_over` is false when speech over playback cannot be heard
    /// (a Bluetooth headset is the only microphone: it is closed while a reply plays).
    Opened { source: String, talk_over: bool },
    /// The microphone level, about ten times a second.
    Level(Level),
    /// Speech started. `over_playback` carries why it confirmed over our own audio: the owner
    /// stops playback (and only playback).
    Hearing {
        id: u64,
        over_playback: Option<BargeTrigger>,
    },
    /// The utterance ended and is being transcribed.
    Heard { id: u64 },
    /// Standby's detector heard “Hey Dial” open this utterance while it continues.
    /// A display cue only: the transcript still decides whether and where it goes.
    WakeHeard { id: u64 },
    /// Local standby only: resolve a possible bare address, never submit these words.
    WakeCandidate { id: u64, text: String },
    /// Tentative local recognition for display only.
    Preview {
        id: u64,
        text: String,
        token: Option<String>,
    },
    /// Full local decode held for this revision. None revokes a previous hold.
    Held {
        id: u64,
        draft: Option<(String, String)>,
    },
    /// What was said (empty when the audio held no words), or why transcription failed.
    Transcript {
        id: u64,
        text: Result<String, String>,
    },
    /// The microphone closed: `None` when stopped by the owner.
    Closed { error: Option<String> },
}

pub type EventSink = Arc<dyn Fn(ListenEvent) + Send + Sync>;

/// Our own playback, as the listener sees it: whether something is playing and the echo
/// reference of the current clip.
#[derive(Default)]
pub struct Playback {
    state: Mutex<PlaybackState>,
}

#[derive(Default)]
struct PlaybackState {
    playing: usize,
    current: Option<PlaybackClip>,
    previous: Option<PlaybackClip>,
}

struct PlaybackClip {
    envelope: Arc<PlaybackEnvelope>,
    began: Instant,
    ended: Option<Instant>,
}

impl PlaybackClip {
    fn audible_at(&self, at: Instant) -> bool {
        at >= self.began
            && self
                .ended
                .is_none_or(|end| at.saturating_duration_since(end) < ECHO_TAIL)
    }
}

impl Playback {
    /// A clip starts: returns the envelope to meter it into. Call [`Playback::end`] after.
    pub fn begin(&self) -> Arc<PlaybackEnvelope> {
        self.begin_at(Instant::now())
    }

    fn begin_at(&self, now: Instant) -> Arc<PlaybackEnvelope> {
        let mut state = self.lock();
        let envelope = Arc::new(PlaybackEnvelope::default());
        state.playing += 1;
        state.previous = state.current.take();
        state.current = Some(PlaybackClip {
            envelope: envelope.clone(),
            began: now,
            ended: None,
        });
        envelope
    }

    pub fn end(&self) {
        self.end_at(Instant::now());
    }

    fn end_at(&self, now: Instant) {
        let mut state = self.lock();
        state.playing = state.playing.saturating_sub(1);
        if state.playing == 0
            && let Some(clip) = &mut state.current
        {
            clip.ended = Some(now);
        }
    }

    /// Something of ours is audible: playing, or its echo is still decaying.
    fn echo(&self, at: Instant) -> [Option<Arc<PlaybackEnvelope>>; 2] {
        let state = self.lock();
        [&state.current, &state.previous].map(|clip| {
            clip.as_ref()
                .filter(|clip| clip.audible_at(at))
                .map(|clip| clip.envelope.clone())
        })
    }

    /// Whether our playback or its echo tail is currently audible.
    pub fn audible(&self) -> bool {
        let state = self.lock();
        state.playing > 0
            || state
                .current
                .as_ref()
                .is_some_and(|clip| clip.audible_at(Instant::now()))
    }

    fn playing(&self) -> bool {
        self.lock().playing > 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PlaybackState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// How the current samples may open an utterance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Gate {
    /// Nothing of ours is playing: ordinary voice activity detection.
    Open,
    /// Playback is audible: require confirmed near-end speech on the cleaned signal.
    Playback { threshold: f32, voice: bool },
}

#[derive(Debug, PartialEq)]
pub(super) enum Step {
    Hearing(Option<BargeTrigger>),
    /// The pieces of one utterance (long speech commits in segments).
    Utterance(Vec<Vec<f32>>),
    HeyDial,
    /// “Hey Dial” opened the current utterance; reported once, before it ends.
    WakeHeard,
}

/// Gating, endpointing and utterance assembly.
pub(super) struct Pipeline {
    config: EndpointerConfig,
    check_pause_ms: u32,
    endpointer: Endpointer,
    /// Talk-over detection while our audio plays and no utterance is in progress.
    onset: Option<Onset>,
    /// Runs after echo subtraction, which needs the unfiltered waveform.
    denoiser: Option<Denoiser>,
    pieces: Vec<Vec<f32>>,
    hearing: bool,
    samples: usize,
    limit: usize,
    standby: bool,
    follow_up: Arc<AtomicBool>,
    detector: Option<super::keyword::Detector>,
    wake_heard: bool,
    deferred: bool,
}

impl Pipeline {
    pub(super) fn new(stt: &SttConfig) -> Self {
        let limit_ms = u32::try_from(stt.max_recording_secs.clamp(1, 600)).unwrap_or(600) * 1000;
        let config = EndpointerConfig {
            end_silence_ms: stt.end_silence_ms.clamp(FRAGMENT_PAUSE_MS, 5000),
            min_speech_ms: stt.min_speech_ms.clamp(50, 5000),
            // Pause-free speech commits a segment at least once per recording cap.
            max_segment_ms: EndpointerConfig::default().max_segment_ms.min(limit_ms),
            ..EndpointerConfig::default().scaled(stt.speech_threshold_scale())
        };
        Self {
            config,
            denoiser: stt.noise_suppression.then(Denoiser::new),
            check_pause_ms: stt.end_silence_ms.clamp(100, 5000),
            endpointer: Endpointer::live(config),
            onset: None,
            pieces: Vec::new(),
            hearing: false,
            samples: 0,
            limit: limit_ms as usize * wav::SAMPLE_RATE as usize / 1000,
            standby: false,
            follow_up: Arc::default(),
            detector: None,
            deferred: false,
            wake_heard: false,
        }
    }

    fn enable_standby(&mut self) {
        self.standby = true;
        // Quiet wake phrases can fall below the dictation floor. Keep the adaptive
        // room threshold and minimum voiced duration to reject noise and taps.
        self.config.min_threshold = 0.004 * self.config.threshold_scale;
        // The wake phrase model is tuned on plain microphone audio and runs all day.
        self.denoiser = None;
        self.endpointer = Endpointer::live(self.config);
    }

    fn defer_endpoint(&mut self) {
        self.deferred = true;
        self.endpointer.defer_endpoint();
    }

    fn ready(&self) -> bool {
        // A sentence break in extended speech is often longer than the pause
        // after a short command. Don't count trailing silence as speaking time.
        let pause = self.endpointer.pause_ms();
        let elapsed_ms = self.samples / (wav::SAMPLE_RATE as usize / 1000);
        let check_after = self.endpointer.check_after_ms(
            self.check_pause_ms,
            elapsed_ms.saturating_sub(pause as usize),
        );
        self.hearing
            && self.endpointer.confirmed()
            && !self.endpointer.pending_voice()
            && (pause >= check_after
                || (self.standby
                    && !self.follow_up.load(Ordering::Acquire)
                    && self.endpointer.short_address_paused()))
    }

    fn snapshot(&self) -> Vec<Vec<f32>> {
        let mut audio = self.pieces.clone();
        let last = self.endpointer.candidate();
        if !last.is_empty() {
            audio.push(last);
        }
        audio
    }

    fn settle(&mut self) {
        self.endpointer.finish_at_limit();
        self.hearing = false;
        self.pieces.clear();
        self.finish(&mut Vec::new());
    }

    fn speaking(&self) -> bool {
        self.hearing && self.endpointer.recently_voiced()
    }

    fn capture(&mut self, samples: &mut [f32], at: Instant, playback: &Playback) -> Vec<Step> {
        let mut remaining = samples.len();
        let mut steps = Vec::new();
        for frame in samples.chunks_mut(FRAME) {
            remaining -= frame.len();
            let age = Duration::from_secs_f64(remaining as f64 / f64::from(wav::SAMPLE_RATE));
            let frame_at = at.checked_sub(age).unwrap_or(at);
            let references = playback.echo(frame_at);
            if references.iter().all(Option::is_none) {
                steps.extend(self.admit(frame, Gate::Open));
                continue;
            }
            if self.standby {
                // No talk-over in standby. Never give the recognizer playback or echo audio,
                // even when the waveform reference would allow estimation of near-end speech.
                frame.fill(0.0);
                steps.extend(self.admit(frame, Gate::Open));
                continue;
            }
            // Never relax the echo gate: a sensitive microphone would hear Dial itself.
            let mut threshold = RESIDUAL_GATE * self.config.threshold_scale.max(1.0);
            let mut voice = true;
            for reference in references.iter().flatten() {
                match reference.subtract_echo(frame, frame_at) {
                    Some(gate) => threshold = threshold.max(gate),
                    None => voice = false,
                }
            }
            // Don't feed residuals below the echo floor (or unreferenced playback) to
            // the endpointer, including when an utterance is already in progress.
            if !voice || wav::rms(frame) < threshold {
                frame.fill(0.0);
            }
            steps.extend(self.admit(frame, Gate::Playback { threshold, voice }));
        }
        steps
    }

    fn admit(&mut self, frame: &[f32], gate: Gate) -> Vec<Step> {
        match &mut self.denoiser {
            Some(denoiser) => {
                let cleaned = denoiser.process(frame);
                self.push(&cleaned, gate)
            }
            None => self.push(frame, gate),
        }
    }

    pub(super) fn push(&mut self, samples: &[f32], gate: Gate) -> Vec<Step> {
        let mut steps = Vec::new();
        match gate {
            // An utterance already under way keeps recording over playback.
            Gate::Playback { threshold, voice }
                if !self.hearing && !self.endpointer.in_speech() =>
            {
                let onset = self.onset.get_or_insert_with(Onset::new);
                if let Some((pre_roll, trigger)) = onset.push(samples, threshold, voice) {
                    self.onset = None;
                    // Onset was measured against playback; recalibrating on the first word
                    // could mistake it for room noise.
                    #[cfg(feature = "voice")]
                    let gated = self.endpointer.speech_gate_enabled();
                    self.endpointer = Endpointer::live(EndpointerConfig {
                        calibrate_ms: 0,
                        ..self.config
                    });
                    if self.deferred {
                        self.endpointer.defer_endpoint();
                    }
                    self.hearing = true;
                    steps.push(Step::Hearing(Some(trigger)));
                    self.feed(&pre_roll, &mut steps);
                    // The playback detector already verified this onset. Restore
                    // normal microphone gating for subsequent utterances.
                    #[cfg(feature = "voice")]
                    if gated {
                        self.endpointer.enable_speech_gate();
                    }
                }
            }
            _ => {
                // Unconfirmed audio heard over playback is echo: discard it.
                self.onset = None;
                self.feed(samples, &mut steps);
            }
        }
        steps
    }

    fn preview_ready(&self, previous: usize) -> bool {
        if !self.hearing || (self.standby && !self.follow_up.load(Ordering::Relaxed)) {
            return false;
        }
        // Bound speculative re-decoding for long dictation. Finals keep all audio.
        if self.samples > 12 * wav::SAMPLE_RATE as usize {
            return false;
        }
        let interval_ms = if previous == 0 { 450 } else { 600 };
        self.samples >= previous + interval_ms * wav::SAMPLE_RATE as usize / 1000
            && (previous == 0 || self.speaking())
    }

    fn preview_audio(&self, previous: usize) -> Option<Vec<f32>> {
        if !self.preview_ready(previous) {
            return None;
        }
        // Include committed segments without consuming the original audio.
        let mut audio = self.pieces.concat();
        audio.extend_from_slice(self.endpointer.preview_audio());
        Some(audio)
    }

    /// The capture is closing: commit speech in progress.
    pub(super) fn flush(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        if let Some(denoiser) = &mut self.denoiser {
            let tail = denoiser.finish();
            self.feed(&tail, &mut steps);
        }
        for EndpointerEvent::Segment(segment) in self.endpointer.flush() {
            self.pieces.push(segment);
        }
        self.finish(&mut steps);
        steps
    }

    fn feed(&mut self, samples: &[f32], steps: &mut Vec<Step>) {
        for frame in samples.chunks(FRAME) {
            let was_in_speech = self.endpointer.in_speech();
            for EndpointerEvent::Segment(segment) in self.endpointer.push(frame) {
                self.pieces.push(segment);
            }
            if self.pieces.is_empty()
                && let Some(detector) = &mut self.detector
                && let Some((audio, onset, end, pause)) = self.endpointer.keyword_candidate()
            {
                detector.update(audio);
                if self.hearing && !self.wake_heard && detector.leading(onset) {
                    self.wake_heard = true;
                    steps.push(Step::WakeHeard);
                }
                if self.hearing && pause >= 270 && detector.bare_address(onset, end) {
                    self.endpointer.finish_at_limit();
                    steps.push(Step::HeyDial);
                    self.hearing = false;
                    self.finish(steps);
                    continue;
                }
            }
            // A short opening clause of a request is not another wake address.
            if !self.deferred
                && self.standby
                && self.pieces.is_empty()
                && self.endpointer.short_address_paused()
                && !self.follow_up.load(Ordering::Relaxed)
            {
                for EndpointerEvent::Segment(segment) in self.endpointer.finish_at_limit() {
                    self.pieces.push(segment);
                }
            }
            if !self.endpointer.in_speech() && (was_in_speech || !self.pieces.is_empty()) {
                // Also close a confirmed talk-over that didn't reach the STT minimum.
                self.finish(steps);
            } else if self.endpointer.in_speech() {
                self.samples += frame.len();
                if !self.hearing && self.endpointer.confirmed_speech() {
                    self.hearing = true;
                    steps.push(Step::Hearing(None));
                }
                // Enforce the utterance cap even during a pause, independently of STT segments.
                if self.samples >= self.limit {
                    for EndpointerEvent::Segment(segment) in self.endpointer.finish_at_limit() {
                        self.pieces.push(segment);
                    }
                    // The cap is a memory limit, not an end-of-turn signal. Never
                    // dispatch an in-flight or truncated candidate at this boundary.
                    if self.deferred {
                        self.pieces.clear();
                    }
                    self.finish(steps);
                }
            }
        }
    }

    fn finish(&mut self, steps: &mut Vec<Step>) {
        if let Some(detector) = &mut self.detector {
            detector.reset();
        }
        if self.hearing || !self.pieces.is_empty() {
            if !self.hearing {
                steps.push(Step::Hearing(None));
            }
            steps.push(Step::Utterance(std::mem::take(&mut self.pieces)));
        }
        self.hearing = false;
        self.wake_heard = false;
        self.samples = 0;
    }
}

enum Recognition {
    Final,
    Preview,
    Standby(Arc<AtomicBool>),
}

/// Dropping closes capture without waiting. Trailing audio is still subject to
/// local admission; incomplete speech is never a transcript for submission.
/// [`Listener::cancel`] discards them instead.
pub struct Listener {
    stop: Arc<AtomicBool>,
    abort: Arc<AtomicBool>,
    follow_up: Arc<AtomicBool>,
    bare_wake: Arc<AtomicBool>,
    send_held: mpsc::SyncSender<String>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Listener {
    /// Request a checked send of the displayed local draft, never client-provided text.
    pub fn send_held(&self, token: String) -> bool {
        self.send_held.try_send(token).is_ok()
    }

    /// Synchronous response channel for the standby owner's WakeCandidate handler.
    pub fn bare_wake_flag(&self) -> Arc<AtomicBool> {
        self.bare_wake.clone()
    }

    /// The wake owner sets this while waiting for a request, so capture allows
    /// normal conversational pauses instead of ending at a short address.
    pub fn follow_up_flag(&self) -> Arc<AtomicBool> {
        self.follow_up.clone()
    }

    /// Open the session microphone. Fails only when recognition is unavailable; a microphone
    /// that cannot open is reported as [`ListenEvent::Closed`] with its error.
    pub fn start(env: &VoiceEnv, playback: Arc<Playback>, events: EventSink) -> Result<Self> {
        ensure!(
            env.voice.stt.enabled,
            "speech recognition is disabled (set voice.stt.enabled = true)"
        );
        let backend = stt::resolve_backend(env)?;
        Self::spawn(env, backend, playback, events, Recognition::Final)
    }

    pub(super) fn start_preview(
        env: &VoiceEnv,
        playback: Arc<Playback>,
        events: EventSink,
    ) -> Result<Self> {
        ensure!(env.voice.stt.enabled, "speech recognition is disabled");
        let backend = stt::resolve_backend(env)?;
        Self::spawn(env, backend, playback, events, Recognition::Preview)
    }

    pub(super) fn start_standby(
        env: &VoiceEnv,
        backend: SttBackend,
        playback: Arc<Playback>,
        events: EventSink,
    ) -> Result<Self> {
        ensure!(
            !matches!(backend, SttBackend::OpenAi),
            "standby recognition must be local"
        );
        Self::spawn(
            env,
            backend,
            playback,
            events,
            Recognition::Standby(Arc::default()),
        )
    }

    fn spawn(
        env: &VoiceEnv,
        backend: SttBackend,
        playback: Arc<Playback>,
        events: EventSink,
        recognition: Recognition,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let abort = Arc::new(AtomicBool::new(false));
        let bare_wake = Arc::<AtomicBool>::default();
        let follow_up = match &recognition {
            Recognition::Standby(flag) => flag.clone(),
            _ => Arc::default(),
        };
        let env = env.clone();
        let (send_held, requests) = mpsc::sync_channel(1);
        let thread = {
            let bare_wake = bare_wake.clone();
            let (stop, abort) = (stop.clone(), abort.clone());
            thread::Builder::new()
                .name("dial-voice-listener".into())
                .spawn(move || {
                    run(
                        &env,
                        backend,
                        &playback,
                        &events,
                        (&stop, &abort, &bare_wake),
                        recognition,
                        requests,
                    )
                })?
        };
        Ok(Self {
            stop,
            abort,
            follow_up,
            bare_wake,
            send_held,
            thread: Some(thread),
        })
    }

    /// Close the microphone and wait for the capture to end. What it heard is still reported.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Close the microphone and discard what it heard, including transcription in flight.
    pub fn cancel(self) {
        self.abort.store(true, Ordering::SeqCst);
    }

    /// Discard captured speech and confirm the recorder has released its device.
    pub fn cancel_and_wait(mut self) -> bool {
        self.abort.store(true, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
        self.thread
            .take()
            .is_some_and(|thread| thread.join().is_ok())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Which microphone to open, and whether it must close while a reply plays.
fn input(stt: &SttConfig) -> (SttConfig, bool) {
    #[cfg_attr(not(all(feature = "voice", target_os = "macos")), allow(unused_mut))]
    let mut config = stt.clone();
    #[cfg(all(feature = "voice", target_os = "macos"))]
    if uses_default(stt) {
        // A Bluetooth headset microphone forces the headset into its hands-free profile,
        // degrading and clipping our replies. Listen through another microphone; with none,
        // close the headset microphone while a reply plays (no talk-over) instead.
        match super::barge_in::macos::monitor_input() {
            super::barge_in::macos::MonitorInput::Default => {}
            super::barge_in::macos::MonitorInput::Other(name) => config.input_device = name,
            super::barge_in::macos::MonitorInput::Unavailable => return (config, true),
        }
    }
    (config, false)
}

#[cfg_attr(not(all(feature = "voice", target_os = "macos")), allow(dead_code))]
fn uses_default(stt: &SttConfig) -> bool {
    stt.capture != CaptureChoice::Command
        && stt.capture_command.is_empty()
        && stt.input_device.trim().is_empty()
}

/// Only restart system inputs, never relaunch a user-supplied command or
/// silently re-arm background wake capture. Reset the budget only after
/// sustained delivery so a flapping device cannot reopen in a tight loop.
fn recover_input(config: &SttConfig, standby: bool, attempts: u8) -> bool {
    !standby
        && attempts < 3
        && config.capture_command.is_empty()
        && config.capture != CaptureChoice::Command
}

// Final and preview workers independently verify the exact audio they decode.
#[cfg(feature = "voice")]
fn contains_voice(audio: &[f32]) -> bool {
    let mut detector = super::endpointer::SpeechGate::default();
    audio
        .as_chunks::<{ earshot::FRAME_SIZE }>()
        .0
        .iter()
        .any(|frame| detector.push(frame))
}

#[cfg(not(feature = "voice"))]
fn contains_voice(_: &[f32]) -> bool {
    true
}

// Repeated decoder tails can follow unrelated words. Don't turn the remaining
// prefix into an instruction: reject the unreliable utterance as a whole.
fn looping(text: &str) -> bool {
    let words: Vec<_> = text
        .split_whitespace()
        .rev()
        .take(96)
        .map(|w| {
            w.trim_matches(|c: char| c.is_ascii_punctuation())
                .to_lowercase()
        })
        .collect();
    (1..=16.min(words.len() / 6)).any(|n| {
        let length = (6 * n).max(12);
        length <= words.len() && words[n..length] == words[..length - n]
    })
}

struct Draft {
    id: u64,
    audio: Vec<f32>,
}

/// Raise quiet, verified speech toward 10% peak without changing the raw
/// capture, echo thresholds or level meter. Limit background lift to 4x.
fn boost_quiet_speech(audio: &mut [f32]) {
    let peak = audio.iter().map(|s| s.abs()).fold(0.0, f32::max);
    if peak > 0.0 && peak < 0.1 {
        let gain = (0.1 / peak).min(4.0);
        for sample in audio {
            *sample *= gain;
        }
    }
}

/// A rendezvous channel drops intermediate snapshots while recognition is busy.
/// Only preview subscribers receive events; final-only listeners can still predecode.
fn preview_worker(
    stream: Arc<stt::Stream>,
    abort: Arc<AtomicBool>,
    results: Option<mpsc::Sender<(u64, String)>>,
    check_voice: bool,
    clock: Option<Instant>,
) -> Option<mpsc::SyncSender<Draft>> {
    if !stream.local() {
        return None;
    }
    let (send, queue) = mpsc::sync_channel::<Draft>(0);
    thread::Builder::new()
        .name("dial-speech-preview".into())
        .spawn(move || {
            for Draft { id, mut audio } in queue {
                if abort.load(Ordering::Acquire) {
                    break;
                }
                if check_voice {
                    if !contains_voice(&audio) {
                        continue;
                    }
                    boost_quiet_speech(&mut audio);
                }
                if let Ok(text) = stream.preview(id, audio, &abort)
                    && let Some(results) = &results
                    && !text.is_empty()
                    && !looping(&text)
                    && !abort.load(Ordering::Acquire)
                {
                    if let Some(start) = clock {
                        eprintln!(
                            "voice utterance={id} preview_at_ms={}",
                            start.elapsed().as_millis()
                        );
                    }
                    let _ = results.send((id, text));
                }
            }
        })
        .ok()?;
    Some(send)
}

fn run(
    env: &VoiceEnv,
    backend: SttBackend,
    playback: &Playback,
    events: &EventSink,
    (stop, abort, bare_wake): (&Arc<AtomicBool>, &Arc<AtomicBool>, &AtomicBool),
    recognition: Recognition,
    requests: mpsc::Receiver<String>,
) {
    let (mut config, mut pause_for_playback) = input(&env.voice.stt);
    let timings = std::env::var_os("DIAL_VOICE_TIMINGS").is_some_and(|value| value == "1");
    let session_start = Instant::now();
    // Custom PCM feeds may already have their own VAD. Standby uses its keyword model.
    let check_voice = matches!(recognition, Recognition::Preview)
        && config.capture_command.is_empty()
        && config.capture != CaptureChoice::Command;
    let stream = Arc::new(stt::Stream::new(env, backend));
    let resident = stream.resident();
    let final_only = matches!(recognition, Recognition::Final);
    let (preview_send, preview_results) = mpsc::channel();
    let previews = match &recognition {
        Recognition::Final if !resident => None,
        _ => preview_worker(
            stream.clone(),
            abort.clone(),
            (!final_only).then_some(preview_send),
            check_voice,
            timings.then_some(session_start),
        ),
    };
    let mut last_preview = None;
    // Only one recognition in flight. Capture owns admission and retains the
    // originals through STT so a stale result can never split a continuation.
    let (jobs, queue) = mpsc::channel::<Candidate>();
    let (send, results) = mpsc::channel();
    let standby = matches!(recognition, Recognition::Standby(_));
    {
        let (env, abort, events) = (env.clone(), abort.clone(), events.clone());
        thread::spawn(move || {
            let mut detector = turn::Detector::new(&env);
            // Wake-word standby can run all day without an utterance.
            if !standby {
                detector.prewarm();
                stream.prewarm();
            }
            loop {
                let Candidate {
                    id,
                    revision,
                    expired,
                    mut pieces,
                } = match queue.recv_timeout(Duration::from_secs(120)) {
                    Ok(job) => job,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        detector = turn::Detector::new(&env);
                        stream.release_idle();
                        continue;
                    }
                };
                if abort.load(Ordering::Acquire) {
                    break;
                }
                let decode_start = Instant::now();
                let answer = if check_voice && !pieces.iter().any(|piece| contains_voice(piece)) {
                    Answer::Final(Ok(String::new()))
                } else {
                    if check_voice {
                        for piece in &mut pieces {
                            boost_quiet_speech(piece);
                        }
                    }
                    let recover = !final_only && !standby && revision.is_some() && stream.local();
                    if expired {
                        Answer::Final(transcribe(&pieces, |piece| {
                            stream.finish(id, piece, &abort)
                        }))
                    } else {
                        recognize(&detector, &stream, id, &pieces, &abort, standby, recover)
                    }
                };
                if timings {
                    eprintln!(
                        "voice utterance={id} admission_and_decode_ms={}",
                        decode_start.elapsed().as_millis()
                    );
                }
                if abort.load(Ordering::Acquire) {
                    break;
                }
                if let Some(revision) = revision {
                    let _ = send.send((id, revision, answer));
                } else {
                    // A closed microphone cannot wait for more audio. It is still
                    // not permission to submit an unfinished thought.
                    let text = match answer {
                        Answer::Final(text) => text,
                        Answer::Hold(_) | Answer::Draft(_) => Ok(String::new()),
                    };
                    events(ListenEvent::Transcript { id, text });
                }
            }
        });
    }
    let mut checked = None;
    // A turn held without a draft to show, sent once its silence runs out.
    let mut stalled = None;
    let mut held: Option<Held> = None;
    let mut preview: Option<Held> = None;
    let mut requested: Option<Held> = None;
    let mut busy = false;
    let mut pipeline = Pipeline::new(&config);
    #[cfg(feature = "voice")]
    if !standby && config.capture_command.is_empty() && config.capture != CaptureChoice::Command {
        pipeline.endpointer.enable_speech_gate();
    }
    let mut preparing = None;
    if let Recognition::Standby(follow_up) = recognition {
        pipeline.follow_up = follow_up;
        pipeline.enable_standby();
        if let Some(root) = super::keyword::installed(&env.user_dir) {
            pipeline.detector = super::keyword::Detector::open(&root).ok();
        }
    }
    pipeline.defer_endpoint();
    let mut next_id = 0u64;
    let mut current = None;
    let mut deliver = |steps: Vec<Step>, current: &mut Option<u64>| {
        for step in steps {
            match step {
                Step::Hearing(over_playback) => {
                    next_id += 1;
                    if timings {
                        eprintln!(
                            "voice utterance={next_id} hearing_at_ms={}",
                            session_start.elapsed().as_millis()
                        );
                    }
                    *current = Some(next_id);
                    events(ListenEvent::Hearing {
                        id: next_id,
                        over_playback,
                    });
                }
                Step::WakeHeard => {
                    if let Some(id) = *current {
                        events(ListenEvent::WakeHeard { id });
                    }
                }
                Step::HeyDial | Step::Utterance(_) => {
                    let id = current.take().expect("hearing precedes an utterance");
                    events(ListenEvent::Heard { id });
                    match step {
                        Step::HeyDial => events(ListenEvent::Transcript {
                            id,
                            text: Ok("Hey Dial".into()),
                        }),
                        Step::Utterance(pieces) if !pieces.is_empty() => {
                            let _ = jobs.send(Candidate {
                                id,
                                revision: None,
                                expired: false,
                                pieces,
                            });
                        }
                        _ => events(ListenEvent::Transcript {
                            id,
                            text: Ok(String::new()),
                        }),
                    }
                }
            }
        }
    };
    let mut opened = false;
    let mut attempts = 0;
    let mut recovering = false;
    let error = loop {
        if stop.load(Ordering::SeqCst) || abort.load(Ordering::SeqCst) {
            break None;
        }
        if recovering {
            attempts += 1;
            events(ListenEvent::Recovering { attempt: attempts });
            // 300 ms, 900 ms, 2.7 s. Check cancellation during backoff.
            for _ in 0..10 * 3u32.pow(u32::from(attempts - 1)) {
                if stop.load(Ordering::Acquire) || abort.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(30));
            }
            (config, pause_for_playback) = input(&env.voice.stt);
            recovering = false;
            continue;
        }
        if pause_for_playback && playback.playing() {
            thread::sleep(Duration::from_millis(30));
            continue;
        }
        let follow_default = !standby && uses_default(&env.voice.stt);
        let (capture, rx) = match Capture::start_live(&config, stop, follow_default) {
            Ok(started) => started,
            Err(_) if stop.load(Ordering::SeqCst) => break None,
            Err(_) if attempts > 0 && recover_input(&config, standby, attempts) => {
                recovering = true;
                continue;
            }
            Err(error) => break Some(format!("{error:#}")),
        };
        // Provision only for a working system mic, not custom audio feeds.
        if !opened
            && pipeline.standby
            && pipeline.detector.is_none()
            && config.capture_command.is_empty()
        {
            preparing = super::keyword::prepare(&env.user_dir, abort);
        }
        // Playback references and recorder chunks are compared before either endpointing
        // or queuing audio for transcription, independently of the platform's player.
        let mut loudest = 0f32;
        let mut last_audio = None;
        let started = Instant::now();
        let mut reported = started;
        let ended = 'capture: loop {
            if stop.load(Ordering::SeqCst) || abort.load(Ordering::SeqCst) {
                break None;
            }
            if pause_for_playback && playback.playing() {
                // A temporary headset close is not an endpoint. Preserve the
                // same capture revision across playback and re-opening.
                break Some(None);
            }
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(Ok(mut chunk)) if !chunk.samples.is_empty() => {
                    if !opened {
                        if timings {
                            eprintln!(
                                "voice opened_at_ms={} retry={attempts}",
                                session_start.elapsed().as_millis()
                            );
                        }
                        events(ListenEvent::Opened {
                            source: capture.source().to_owned(),
                            talk_over: !pause_for_playback && !pipeline.standby,
                        });
                        opened = true;
                    }
                    if started.elapsed() >= Duration::from_secs(60) {
                        attempts = 0;
                    }
                    last_audio = Some(Instant::now());
                    loudest = loudest.max(wav::rms(&chunk.samples));
                    deliver(
                        pipeline.capture(&mut chunk.samples, chunk.at, playback),
                        &mut current,
                    );
                }
                Ok(Err(error)) => break Some(Some(format!("microphone capture failed: {error}"))),
                Ok(Ok(_)) | Err(mpsc::RecvTimeoutError::Timeout) => {
                    if last_audio.unwrap_or(started).elapsed() >= CAPTURE_STALL {
                        if stop.load(Ordering::SeqCst) || abort.load(Ordering::SeqCst) {
                            break None;
                        }
                        break Some(Some(format!(
                            "microphone {} delivered no audio samples for {} seconds; check input device and microphone permissions, then restart listening",
                            capture.source(),
                            CAPTURE_STALL.as_secs()
                        )));
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Some(Some(format!("microphone {} closed", capture.source())));
                }
            }
            if !opened {
                continue;
            }
            let request = requests.try_recv().ok();
            // Serialize previews with full results. A partial can request a fresh
            // check, but can never supply the text of a transcript.
            if let Ok((id, text)) = preview_results.try_recv()
                && current == Some(id)
                && held.is_none()
                && requested.is_none()
            {
                preview =
                    (!standby).then(|| Held::new(id, pipeline.endpointer.revision(), text.clone()));
                let token = preview.as_ref().map(|p| p.token.clone());
                events(ListenEvent::Preview { id, text, token });
            }
            if let Some(mut draft) = preview.take_if(|p| request.as_ref() == Some(&p.token))
                && current == Some(draft.id)
            {
                // Include audio up to the click even if the preview lagged.
                // Speech during the check cancels this permission.
                draft.revision = pipeline.endpointer.revision();
                requested = Some(draft);
            }
            if let Some(old) = requested.take_if(|p| !p.matches(current, &pipeline)) {
                // Don't leave a consumed token on screen after a restart.
                events(ListenEvent::Held {
                    id: old.id,
                    draft: None,
                });
                last_preview = None;
            }
            if let Some(old) = held.take_if(|h| !h.matches(current, &pipeline)) {
                events(ListenEvent::Held {
                    id: old.id,
                    draft: None,
                });
            }
            // Silence does not change the revision. Reuse a checked full decode.
            let release = held
                .as_ref()
                .filter(|h| h.ready(&pipeline, request.as_deref()))
                .map(|h| (h.id, h.revision, Answer::Final(Ok(h.text.clone()))));
            if let Some((id, revision, answer)) = release.or_else(|| results.try_recv().ok()) {
                busy = false;
                // Process audio already queued during inference before admission.
                loop {
                    match rx.try_recv() {
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            break 'capture Some(Some("microphone closed".into()));
                        }
                        Ok(Ok(mut chunk)) => {
                            if !chunk.samples.is_empty() {
                                last_audio = Some(Instant::now());
                                loudest = loudest.max(wav::rms(&chunk.samples));
                                deliver(
                                    pipeline.capture(&mut chunk.samples, chunk.at, playback),
                                    &mut current,
                                );
                            }
                        }
                        Ok(Err(error)) => {
                            break 'capture Some(Some(format!(
                                "microphone capture failed: {error}"
                            )));
                        }
                    }
                }
                if current == Some(id)
                    && revision == pipeline.endpointer.revision()
                    && !abort.load(Ordering::Acquire)
                    && !stop.load(Ordering::Acquire)
                {
                    if pipeline.endpointer.pending_voice() {
                        if held.is_none() {
                            checked = None;
                        }
                    } else {
                        let manual = requested.take();
                        let answer = match &manual {
                            Some(draft) => draft.checked_answer(answer),
                            None => answer,
                        };
                        let text = match answer {
                            Answer::Final(text) => Some(text),
                            Answer::Hold(Some(text)) => {
                                bare_wake.store(false, Ordering::Release);
                                events(ListenEvent::WakeCandidate { id, text });
                                let bare = bare_wake.swap(false, Ordering::AcqRel);
                                if !bare {
                                    stalled = Some((id, revision));
                                }
                                bare.then(String::new).map(Ok)
                            }
                            Answer::Draft(text) => {
                                preview = None;
                                let mut draft = Held::new(id, revision, text);
                                draft.review = manual.is_some();
                                events(ListenEvent::Held {
                                    id,
                                    draft: Some((draft.token.clone(), draft.text.clone())),
                                });
                                held = Some(draft);
                                None
                            }
                            Answer::Hold(None) => {
                                stalled = Some((id, revision));
                                None
                            }
                        };
                        if let Some(text) = text {
                            pipeline.settle();
                            held = None;
                            preview = None;
                            current = None;
                            if timings {
                                eprintln!(
                                    "voice utterance={id} final_at_ms={}",
                                    session_start.elapsed().as_millis()
                                );
                            }
                            events(ListenEvent::Heard { id });
                            events(ListenEvent::Transcript { id, text });
                        }
                    }
                }
            }
            if !busy
                && let Some(id) = current
                && (pipeline.ready()
                    || requested.as_ref().is_some_and(|p| {
                        p.matches(current, &pipeline) && !pipeline.endpointer.pending_voice()
                    }))
            {
                let revision = pipeline.endpointer.revision();
                let expired = stalled == Some((id, revision))
                    && pipeline.endpointer.pause_ms() >= pipeline.endpointer.hold_ms(false);
                if expired || checked != Some((id, revision)) {
                    let job = Candidate {
                        id,
                        revision: Some(revision),
                        expired,
                        pieces: pipeline.snapshot(),
                    };
                    if jobs.send(job).is_err() {
                        break Some(Some("turn detector stopped".into()));
                    }
                    checked = Some((id, revision));
                    stalled = None;
                    busy = true;
                }
            }
            if reported.elapsed() >= LEVEL_INTERVAL {
                events(ListenEvent::Level(Level {
                    rms: std::mem::take(&mut loudest),
                    speech: last_audio.is_some_and(|at| at.elapsed() < Duration::from_millis(250))
                        && pipeline.speaking(),
                }));
                if let Some(rx) = &preparing
                    && !pipeline.endpointer.in_speech()
                {
                    match rx.try_recv() {
                        Ok(root) => {
                            pipeline.detector = super::keyword::Detector::open(&root).ok();
                            preparing = None;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => preparing = None,
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                }
                if let (Some(send), Some(id)) = (&previews, current)
                    && held.is_none()
                    && (!resident || !busy)
                {
                    let previous = last_preview
                        .filter(|&(n, _, _)| n == id)
                        .map_or(0, |(_, samples, _)| samples);
                    // Take one snapshot after the last word, even when the last regular
                    // preview ended mid-word. Retry if the local recognizer was busy.
                    let pause =
                        pipeline.endpointer.pause_ms() as usize * wav::SAMPLE_RATE as usize / 1000;
                    let at = pipeline.samples;
                    let revision = pipeline.endpointer.revision();
                    let paused = !pipeline.standby
                        && pause >= 3200
                        && if resident {
                            !matches!(last_preview, Some((turn, _, Some(r))) if turn == id && r == revision)
                        } else {
                            previous < at.saturating_sub(pause)
                        };
                    // At a pause decode exactly the trimmed candidate. Any continuation
                    // changes the samples and forces a new decode at admission.
                    // A final-only client cannot use intermediate drafts. Decode once
                    // the candidate has its trailing silence, not every 600 ms.
                    let trimmed = paused && pipeline.pieces.is_empty();
                    let audio = if trimmed {
                        pipeline
                            .preview_ready(0)
                            .then(|| pipeline.endpointer.candidate())
                    } else if !final_only {
                        pipeline.preview_audio(if paused { 0 } else { previous })
                    } else {
                        None
                    };
                    if let Some(audio) = audio
                        && !audio.is_empty()
                        && send.try_send(Draft { id, audio }).is_ok()
                    {
                        last_preview = Some((id, at, paused.then_some(revision)));
                    }
                }
                reported = Instant::now();
            }
        };
        capture.stop();
        match ended {
            None => {
                // Closing the microphone (mute) keeps speech that was in progress.
                if !abort.load(Ordering::SeqCst) {
                    deliver(pipeline.flush(), &mut current);
                }
                break None;
            }
            Some(None) => continue,
            Some(Some(error)) => {
                if recover_input(&config, standby, attempts) {
                    recovering = true;
                    if let Some(id) = current.take() {
                        events(ListenEvent::Heard { id });
                        events(ListenEvent::Transcript {
                            id,
                            text: Ok(String::new()),
                        });
                    }
                    // Never join speech across devices. An old inference result
                    // cannot match a future id; keep busy until it drains.
                    checked = None;
                    held = None;
                    preview = None;
                    requested = None;
                    last_preview = None;
                    pipeline = Pipeline::new(&config);
                    #[cfg(feature = "voice")]
                    pipeline.endpointer.enable_speech_gate();
                    pipeline.defer_endpoint();
                    opened = false;
                    continue;
                }
                // A capture failure must not force a transcript.
                break Some(error);
            }
        }
    };
    if let Some(id) = current {
        events(ListenEvent::Heard { id });
        events(ListenEvent::Transcript {
            id,
            text: Ok(String::new()),
        });
    }
    drop(jobs);
    events(ListenEvent::Closed { error });
}

struct Candidate {
    id: u64,
    revision: Option<u64>,
    /// The hold ran out: transcribe without asking the turn models again.
    expired: bool,
    pieces: Vec<Vec<f32>>,
}

struct Held {
    id: u64,
    revision: u64,
    token: String,
    text: String,
    finished: bool,
    /// The words changed under an explicit send: only another one releases them.
    review: bool,
}

impl Held {
    fn new(id: u64, revision: u64, text: String) -> Self {
        Self {
            id,
            revision,
            token: format!("{:032x}", rand::random::<u128>()),
            finished: turn::finished_sentence(&text),
            review: false,
            text,
        }
    }

    fn matches(&self, current: Option<u64>, pipeline: &Pipeline) -> bool {
        current == Some(self.id) && pipeline.endpointer.revision() == self.revision
    }

    // Explicit consent overrides a semantic hold only for matching words.
    // A changed decode needs its own review; noise and errors stay rejected.
    fn checked_answer(&self, answer: Answer) -> Answer {
        match answer {
            Answer::Final(Ok(text)) | Answer::Draft(text) if !text.is_empty() => {
                if text == self.text {
                    Answer::Final(Ok(text))
                } else {
                    Answer::Draft(text)
                }
            }
            other => other,
        }
    }

    fn ready(&self, pipeline: &Pipeline, request: Option<&str>) -> bool {
        // Count captured silence, never time spent stalled or reopening a mic.
        self.revision == pipeline.endpointer.revision()
            && !pipeline.endpointer.pending_voice()
            && (request == Some(self.token.as_str())
                || (!self.review
                    && pipeline.ready()
                    && pipeline.endpointer.pause_ms()
                        >= pipeline.endpointer.hold_ms(self.finished)))
    }
}

enum Answer {
    Hold(Option<String>),
    Draft(String),
    Final(Result<String, String>),
}

fn recognize(
    detector: &turn::Detector<'_>,
    stream: &stt::Stream,
    id: u64,
    pieces: &[Vec<f32>],
    abort: &Arc<AtomicBool>,
    standby: bool,
    recover: bool,
) -> Answer {
    let decode = || transcribe(pieces, |piece| stream.finish(id, piece, abort));
    match detector.evaluate(pieces, abort) {
        Ok(Decision::Noise) => Answer::Final(Ok(String::new())),
        Ok(Decision::Hold) if !recover => Answer::Hold(if standby { decode().ok() } else { None }),
        Ok(acoustic) => match decode() {
            Ok(text) if !text.is_empty() => match detector.confirm(&text, acoustic, abort) {
                Ok(Decision::Complete) => Answer::Final(Ok(text)),
                Ok(Decision::Noise) => Answer::Final(Ok(String::new())),
                Ok(_) if recover => Answer::Draft(text),
                Ok(_) => Answer::Hold(standby.then_some(text)),
                Err(error) => Answer::Final(Err(format!("{error:#}"))),
            },
            other => Answer::Final(other),
        },
        Err(error) => Answer::Final(Err(format!("{error:#}"))),
    }
}

/// Never submit a partial transcript when a piece fails.
pub(super) fn transcribe(
    pieces: &[Vec<f32>],
    decode: impl Fn(&[f32]) -> Result<String>,
) -> Result<String, String> {
    let mut texts = Vec::new();
    for piece in pieces {
        match decode(piece) {
            Ok(text) if looping(&text) => return Ok(String::new()),
            Ok(text) if !text.trim().is_empty() => texts.push(text.trim().to_owned()),
            Ok(_) => return Ok(String::new()),
            Err(error) => return Err(format!("{error:#}")),
        }
    }
    Ok(texts.join(" "))
}

#[cfg(test)]
mod tests;
