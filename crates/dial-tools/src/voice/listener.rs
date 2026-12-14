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
    capture::Capture,
    dictation::{LEVEL_INTERVAL, Level},
    endpointer::{Endpointer, EndpointerConfig, EndpointerEvent},
    stt::{self, SttBackend},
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
/// A brief continuation stays in capture, before we commit to STT or start/steer a turn.
const CONTINUATION_MS: u32 = 600;

/// What the continuous listener reports. Utterance ids count up from one per listener and
/// arrive in order: `Hearing`, then `Heard`, then exactly one `Transcript` for each id.
#[derive(Debug, Clone, PartialEq)]
pub enum ListenEvent {
    /// The microphone is open. `talk_over` is false when speech over playback cannot be heard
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
    /// Replace the draft for an authorized wake follow-up. Never a committed utterance.
    Preview { id: u64, text: String },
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
    endpointer: Endpointer,
    /// Talk-over detection while our audio plays and no utterance is in progress.
    onset: Option<Onset>,
    pieces: Vec<Vec<f32>>,
    hearing: bool,
    samples: usize,
    limit: usize,
    standby: bool,
    follow_up: Arc<AtomicBool>,
    detector: Option<super::keyword::Detector>,
    wake_heard: bool,
}

impl Pipeline {
    pub(super) fn new(stt: &SttConfig) -> Self {
        let limit_ms = u32::try_from(stt.max_recording_secs.clamp(1, 600)).unwrap_or(600) * 1000;
        let config = EndpointerConfig {
            end_silence_ms: stt
                .end_silence_ms
                .clamp(100, 5000)
                .saturating_add(CONTINUATION_MS)
                .min(5000),
            min_speech_ms: stt.min_speech_ms.clamp(50, 5000),
            // Pause-free speech commits a segment at least once per recording cap.
            max_segment_ms: EndpointerConfig::default().max_segment_ms.min(limit_ms),
            ..Default::default()
        };
        Self {
            config,
            endpointer: Endpointer::live(config),
            onset: None,
            pieces: Vec::new(),
            hearing: false,
            samples: 0,
            limit: limit_ms as usize * wav::SAMPLE_RATE as usize / 1000,
            standby: false,
            follow_up: Arc::default(),
            detector: None,
            wake_heard: false,
        }
    }

    fn enable_standby(&mut self) {
        self.standby = true;
        // Quiet wake phrases can fall below the dictation floor. Keep the adaptive
        // room threshold and minimum voiced duration to reject noise and taps.
        self.config.min_threshold = 0.004;
        self.endpointer = Endpointer::live(self.config);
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
                steps.extend(self.push(frame, Gate::Open));
                continue;
            }
            if self.standby {
                // No talk-over in standby. Never give the recognizer playback or echo audio,
                // even when the waveform reference would allow estimation of near-end speech.
                frame.fill(0.0);
                steps.extend(self.push(frame, Gate::Open));
                continue;
            }
            let mut threshold = RESIDUAL_GATE;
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
            steps.extend(self.push(frame, Gate::Playback { threshold, voice }));
        }
        steps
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
                    self.endpointer = Endpointer::live(EndpointerConfig {
                        calibrate_ms: 0,
                        ..self.config
                    });
                    self.hearing = true;
                    steps.push(Step::Hearing(Some(trigger)));
                    self.feed(&pre_roll, &mut steps);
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

    fn preview_audio(&self, previous: usize) -> Option<Vec<f32>> {
        if !self.standby || !self.hearing || !self.follow_up.load(Ordering::Relaxed) {
            return None;
        }
        let interval_ms = if previous == 0 { 450 } else { 600 };
        if self.samples < previous + interval_ms * wav::SAMPLE_RATE as usize / 1000
            || (previous != 0 && !self.speaking())
        {
            return None;
        }
        // Include committed segments without consuming them. Final recognition
        // still uses the original pieces and never relies on a speculative decode.
        let mut audio = self.pieces.concat();
        audio.extend_from_slice(self.endpointer.preview_audio());
        Some(audio)
    }

    /// The capture is closing: commit speech in progress.
    pub(super) fn flush(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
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
            if self.standby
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

/// A running continuous listener. Dropping it closes the microphone without waiting: speech in
/// progress is still committed and every heard utterance is still transcribed and reported.
/// [`Listener::cancel`] discards them instead.
pub struct Listener {
    stop: Arc<AtomicBool>,
    abort: Arc<AtomicBool>,
    follow_up: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Listener {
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
        Self::spawn(env, backend, playback, events, false)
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
        Self::spawn(env, backend, playback, events, true)
    }

    fn spawn(
        env: &VoiceEnv,
        backend: SttBackend,
        playback: Arc<Playback>,
        events: EventSink,
        standby: bool,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let abort = Arc::new(AtomicBool::new(false));
        let follow_up = Arc::new(AtomicBool::new(false));
        let env = env.clone();
        let thread = {
            let (stop, abort) = (stop.clone(), abort.clone());
            let standby = standby.then(|| follow_up.clone());
            thread::Builder::new()
                .name("dial-voice-listener".into())
                .spawn(move || run(&env, backend, &playback, &events, &stop, &abort, standby))?
        };
        Ok(Self {
            stop,
            abort,
            follow_up,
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

/// Keep speculative work off both capture and ordered final recognition. A rendezvous
/// channel drops intermediate snapshots while the local recognizer is still busy.
fn preview_worker(
    env: VoiceEnv,
    backend: SttBackend,
    abort: Arc<AtomicBool>,
    events: EventSink,
) -> Option<mpsc::SyncSender<(u64, Vec<f32>)>> {
    if matches!(backend, SttBackend::OpenAi) {
        return None;
    }
    let (send, queue) = mpsc::sync_channel::<(u64, Vec<f32>)>(0);
    thread::Builder::new()
        .name("dial-wake-preview".into())
        .spawn(move || {
            for (id, audio) in queue {
                if abort.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(text) = stt::transcribe(&env, &backend, &audio, &abort)
                    && !text.is_empty()
                    && !abort.load(Ordering::Acquire)
                {
                    events(ListenEvent::Preview { id, text });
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
    stop: &Arc<AtomicBool>,
    abort: &Arc<AtomicBool>,
    standby: Option<Arc<AtomicBool>>,
) {
    let (config, pause_for_playback) = input(&env.voice.stt);
    let previews = standby
        .as_ref()
        .and_then(|_| preview_worker(env.clone(), backend.clone(), abort.clone(), events.clone()));
    let mut last_preview = None;
    // Keep fast detections ordered with STT. A delayed background transcript
    // must never consume a newer wake's authorized follow-up window.
    let (jobs, queue) = mpsc::channel::<(u64, Option<Vec<Vec<f32>>>)>();
    let transcriber = {
        let (env, events, abort) = (env.clone(), events.clone(), abort.clone());
        thread::spawn(move || {
            for (id, pieces) in queue {
                if abort.load(Ordering::SeqCst) {
                    return;
                }
                let text = match pieces {
                    Some(pieces) => transcribe(&env, &backend, &pieces, &abort),
                    None => Ok("Hey Dial".to_owned()),
                };
                if abort.load(Ordering::SeqCst) {
                    return;
                }
                events(ListenEvent::Transcript { id, text });
            }
        })
    };
    let mut pipeline = Pipeline::new(&config);
    let mut preparing = None;
    if let Some(follow_up) = standby {
        pipeline.follow_up = follow_up;
        pipeline.enable_standby();
        if let Some(root) = super::keyword::installed(&env.user_dir) {
            pipeline.detector = super::keyword::Detector::open(&root).ok();
        }
    }
    let mut next_id = 0u64;
    let mut current = None;
    let mut deliver = |steps: Vec<Step>, current: &mut Option<u64>| {
        for step in steps {
            match step {
                Step::Hearing(over_playback) => {
                    next_id += 1;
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
                    let audio = if let Step::Utterance(pieces) = step {
                        Some(pieces)
                    } else {
                        None
                    };
                    let id = current.take().expect("hearing precedes an utterance");
                    events(ListenEvent::Heard { id });
                    let _ = jobs.send((id, audio));
                }
            }
        }
    };
    let mut opened = false;
    let error = loop {
        if stop.load(Ordering::SeqCst) || abort.load(Ordering::SeqCst) {
            break None;
        }
        if pause_for_playback && playback.playing() {
            thread::sleep(Duration::from_millis(30));
            continue;
        }
        let (capture, rx) = match Capture::start(&config, stop) {
            Ok(started) => started,
            Err(_) if stop.load(Ordering::SeqCst) => break None,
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
        if !opened {
            events(ListenEvent::Opened {
                source: capture.source().to_owned(),
                talk_over: !pause_for_playback && !pipeline.standby,
            });
            opened = true;
        }
        // Playback references and recorder chunks are compared before either endpointing
        // or queuing audio for transcription, independently of the platform's player.
        let mut loudest = 0f32;
        let mut last_audio = None;
        let mut reported = Instant::now();
        let ended = loop {
            if stop.load(Ordering::SeqCst) || abort.load(Ordering::SeqCst) {
                break None;
            }
            if pause_for_playback && playback.playing() {
                // Close the headset microphone for the reply; finish what was said first.
                deliver(pipeline.flush(), &mut current);
                break Some(None);
            }
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(Ok(mut chunk)) => {
                    last_audio = Some(Instant::now());
                    loudest = loudest.max(wav::rms(&chunk.samples));
                    deliver(
                        pipeline.capture(&mut chunk.samples, chunk.at, playback),
                        &mut current,
                    );
                }
                Ok(Err(error)) => break Some(Some(format!("microphone capture failed: {error}"))),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Some(Some(format!("microphone {} closed", capture.source())));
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
                if let (Some(send), Some(id)) = (&previews, current) {
                    let previous = last_preview
                        .filter(|&(n, _)| n == id)
                        .map_or(0, |(_, samples)| samples);
                    if let Some(audio) = pipeline.preview_audio(previous) {
                        last_preview = Some((id, pipeline.samples));
                        let _ = send.try_send((id, audio));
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
                deliver(pipeline.flush(), &mut current);
                break Some(error);
            }
        }
    };
    drop(jobs);
    events(ListenEvent::Closed { error });
    // Transcription of what was heard finishes on its own thread.
    drop(transcriber);
}

/// Transcribe one utterance's pieces in order and join them. A failed piece is skipped when
/// another produced text.
fn transcribe(
    env: &VoiceEnv,
    backend: &SttBackend,
    pieces: &[Vec<f32>],
    abort: &Arc<AtomicBool>,
) -> Result<String, String> {
    let mut texts = Vec::new();
    let mut failure = None;
    for piece in pieces {
        match stt::transcribe(env, backend, piece, abort) {
            Ok(text) if !text.trim().is_empty() => texts.push(text.trim().to_owned()),
            Ok(_) => {}
            Err(error) => {
                failure.get_or_insert(format!("{error:#}"));
            }
        }
    }
    match failure {
        Some(error) if texts.is_empty() => Err(error),
        _ => Ok(texts.join(" ")),
    }
}

#[cfg(test)]
mod tests;
