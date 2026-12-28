//! Energy- and zero-crossing-based speech endpointer.
//!
//! Transcription backends decode a complete waveform at once. To transcribe while the user is
//! still talking, the continuous 16 kHz mono stream is split into speech segments at natural
//! pauses: each segment is transcribed as it finalizes. An adaptive noise floor measures
//! candidate speech energy, and rapidly crossing frames (e.g. hiss) do not count as voiced.

/// Tunable thresholds. All durations are milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EndpointerConfig {
    pub sample_rate: u32,
    /// Short-time analysis frame size.
    pub frame_ms: u32,
    /// Trailing silence inside a segment that finalizes it.
    pub end_silence_ms: u32,
    /// Shortest speech run that is committed; shorter runs are discarded as noise.
    pub min_speech_ms: u32,
    /// Hard cap on segment length so long pause-free speech still commits periodically.
    pub max_segment_ms: u32,
    /// Audio retained before onset so the first phoneme is never clipped.
    pub pre_roll_ms: u32,
    /// Multiplier for the room noise floor, even during quiet live continuations.
    pub energy_ratio: f32,
    /// EMA weight tracking the ambient noise floor on quiet, non-broadband frames.
    pub floor_attack: f32,
    /// Absolute RMS floor so a near-silent room never trips speech detection.
    pub min_threshold: f32,
    /// Opening audio used to measure the room before any speech is detected; it is replayed
    /// afterwards, so speech in it is kept. Without it, a room louder than
    /// `min_threshold * energy_ratio` reads as endless speech: the floor only adapts on
    /// non-speech frames, so it would never learn that level.
    pub calibrate_ms: u32,
    /// Highest noise floor calibration may set, so speech from the first moment still counts.
    pub max_calibrated_floor: f32,
    /// Factor on the fixed soft-speech limits that apply below `min_threshold`. Set through
    /// [`EndpointerConfig::scaled`], which moves the other thresholds with it.
    pub threshold_scale: f32,
}

impl Default for EndpointerConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            frame_ms: 30,
            end_silence_ms: 600,
            min_speech_ms: 200,
            max_segment_ms: 12_000,
            pre_roll_ms: 240,
            energy_ratio: 2.5,
            floor_attack: 0.05,
            min_threshold: 0.008,
            calibrate_ms: 300,
            max_calibrated_floor: 0.04,
            threshold_scale: 1.0,
        }
    }
}

impl EndpointerConfig {
    /// Require `scale` times the usual level, and margin over the room, before sound is speech.
    pub fn scaled(self, scale: f32) -> Self {
        Self {
            min_threshold: self.min_threshold * scale,
            energy_ratio: 1.0 + (self.energy_ratio - 1.0) * scale,
            threshold_scale: self.threshold_scale * scale,
            ..self
        }
    }

    /// Softest frame accepted once a neural vote or an earlier word confirms speech.
    fn quiet_speech(&self) -> f32 {
        QUIET_SPEECH_RMS * self.threshold_scale
    }

    /// Softest frame that continues speech without a neural vote.
    fn soft_continuation(&self) -> f32 {
        0.004 * self.threshold_scale
    }
}

/// A finalized run of speech: transcribe and commit once.
#[derive(Debug, Clone, PartialEq)]
pub enum EndpointerEvent {
    Segment(Vec<f32>),
}

/// Fixed-capacity ring keeping the most recent `capacity` samples.
struct Ring {
    data: Vec<f32>,
    start: usize,
    len: usize,
}

impl Ring {
    fn new(capacity: usize) -> Self {
        Self {
            data: vec![0.0; capacity],
            start: 0,
            len: 0,
        }
    }

    fn push(&mut self, samples: &[f32]) {
        let cap = self.data.len();
        if cap == 0 {
            return;
        }
        if samples.len() >= cap {
            self.data.copy_from_slice(&samples[samples.len() - cap..]);
            self.start = 0;
            self.len = cap;
            return;
        }
        let pos = (self.start + self.len) % cap;
        let first = samples.len().min(cap - pos);
        self.data[pos..pos + first].copy_from_slice(&samples[..first]);
        if first < samples.len() {
            self.data[..samples.len() - first].copy_from_slice(&samples[first..]);
        }
        let total = self.len + samples.len();
        if total > cap {
            self.start = (self.start + total - cap) % cap;
            self.len = cap;
        } else {
            self.len = total;
        }
    }

    /// Append the retained samples, oldest first, to `target`.
    fn copy_into(&self, target: &mut Vec<f32>) {
        let cap = self.data.len();
        let end = self.start + self.len;
        target.extend_from_slice(&self.data[self.start..end.min(cap)]);
        if end > cap {
            target.extend_from_slice(&self.data[..end - cap]);
        }
    }

    fn reset(&mut self) {
        self.start = 0;
        self.len = 0;
    }
}

/// Earshot consumes 16 ms frames; the acoustic endpointer and recorder use
/// different clocks. Carry every sample and require four votes in 128 ms.
#[cfg(feature = "voice")]
#[derive(Default)]
pub(super) struct SpeechGate {
    detector: earshot::Detector,
    pending: Vec<f32>,
    votes: u8,
}

const VOTE_WINDOW_MS: u32 = 128;
// About -60 dBFS. Only trust this floor for onset with positive neural evidence.
const QUIET_SPEECH_RMS: f32 = 0.001;

#[cfg(feature = "voice")]
impl SpeechGate {
    pub(super) fn push(&mut self, samples: &[f32]) -> bool {
        self.pending.extend_from_slice(samples);
        let (frames, remainder) = self.pending.as_chunks::<{ earshot::FRAME_SIZE }>();
        for frame in frames {
            let voice = self.detector.predict(frame.as_slice()).is_voice();
            self.votes = (self.votes << 1) | u8::from(voice);
        }
        let consumed = self.pending.len() - remainder.len();
        self.pending.drain(..consumed);
        self.votes.count_ones() >= 4
    }
}

/// Sets how long to wait around the semantic check, never the model's verdict.
#[derive(Clone, Copy, Default)]
enum PauseStyle {
    Fast,
    #[default]
    Natural,
    Patient,
}

impl PauseStyle {
    fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "fast" => Self::Fast,
            "patient" => Self::Patient,
            _ => Self::Natural,
        }
    }
}

pub struct Endpointer {
    cfg: EndpointerConfig,
    style: PauseStyle,
    frame_samples: usize,
    /// Partial frame carried to the next push; always shorter than one frame.
    leftover: Vec<f32>,
    in_speech: bool,
    live: bool,
    #[cfg(feature = "voice")]
    speech_gate: Option<Box<SpeechGate>>,
    /// Once confirmed, stays set across internal STT segment boundaries until the endpoint.
    confirmed: bool,
    recent_voice: bool,
    voice_run_ms: u32,
    noise_floor: f32,
    /// Low, stationary energy rejected by the native speech detector.
    room_run: Option<(f32, u32)>,
    /// Loud sound the native speech detector has rejected since it last heard speech.
    noise_ms: u32,
    silence_ms: u32,
    /// Longest pause the speaker has already continued through in this turn.
    internal_pause_ms: u32,
    defer: bool,
    revision: u64,
    /// Frames in the current segment that were above the threshold.
    voiced_ms: u32,
    barge_voiced_ms: u32,
    /// Frames since the playback onset began, counting quiet frames, for its voiced share.
    barge_span_ms: u32,
    barge_gap: bool,
    /// Summed RMS of the frames counted in `barge_voiced_ms`, for the trigger report.
    barge_rms_sum: f32,
    /// Opening frames held for calibration; `None` once the floor is measured.
    calibration: Option<Vec<Vec<f32>>>,
    segment_ms: f64,
    /// Pre-roll included at the start of the current segment; not counted as speech.
    onset_ms: f64,
    segment: Vec<f32>,
    pre_roll: Ring,
}

impl Endpointer {
    pub fn new(cfg: EndpointerConfig) -> Self {
        let frame_samples = ((cfg.sample_rate as u64 * cfg.frame_ms as u64) / 1000).max(1) as usize;
        let pre_roll_samples = (cfg.sample_rate as u64 * cfg.pre_roll_ms as u64 / 1000) as usize;
        Self {
            cfg,
            style: PauseStyle::default(),
            frame_samples,
            leftover: Vec::with_capacity(frame_samples),
            in_speech: false,
            live: false,
            #[cfg(feature = "voice")]
            speech_gate: None,
            confirmed: false,
            recent_voice: false,
            voice_run_ms: 0,
            voiced_ms: 0,
            barge_voiced_ms: 0,
            barge_span_ms: 0,
            barge_gap: false,
            barge_rms_sum: 0.0,
            calibration: (cfg.calibrate_ms > 0).then(Vec::new),
            noise_floor: cfg.min_threshold,
            room_run: None,
            noise_ms: 0,
            silence_ms: 0,
            internal_pause_ms: 0,
            defer: false,
            revision: 0,
            segment_ms: 0.0,
            onset_ms: 0.0,
            segment: Vec::new(),
            pre_roll: Ring::new(pre_roll_samples),
        }
    }

    pub(super) fn live(cfg: EndpointerConfig) -> Self {
        Self {
            live: true,
            style: PauseStyle::parse(&std::env::var("DIAL_VOICE_STYLE").unwrap_or_default()),
            noise_floor: 0.0,
            ..Self::new(cfg)
        }
    }

    #[cfg(feature = "voice")]
    pub(super) fn speech_gate_enabled(&self) -> bool {
        self.speech_gate.is_some()
    }

    #[cfg(feature = "voice")]
    pub(super) fn enable_speech_gate(&mut self) {
        self.speech_gate = Some(Box::default());
        // Cover the detector's vote window in addition to acoustic pre-roll.
        self.pre_roll = Ring::new((self.cfg.pre_roll_ms + VOTE_WINDOW_MS) as usize * 16);
    }

    pub(super) fn confirmed_speech(&self) -> bool {
        self.confirmed && self.voiced_ms > 0
    }

    pub(super) fn pause_ms(&self) -> u32 {
        self.silence_ms
    }

    /// Adapt to observed cadence, never checking before the configured pause.
    /// A resumed hesitation earns a little extra time, not an unbounded wait
    /// after a semantic hold. `elapsed_ms` excludes the current pause.
    pub(super) fn check_after_ms(&self, configured_ms: u32, elapsed_ms: usize) -> u32 {
        let (short, long, grace, cap) = match self.style {
            PauseStyle::Fast => (0, 600, 90, 900),
            PauseStyle::Natural => (0, 900, 180, 1200),
            PauseStyle::Patient => (900, 1350, 360, 1800),
        };
        let sentence_break = if elapsed_ms >= 4000 { long } else { short };
        let cadence = if self.internal_pause_ms >= 300 {
            self.internal_pause_ms.saturating_add(grace).min(cap)
        } else {
            0
        };
        configured_ms.max(sentence_break).max(cadence)
    }

    /// Captured silence after which a turn the models held is sent anyway. They
    /// misjudge finished sentences often enough that a hold must not wait for
    /// more speech. `finished` means the words read as a complete sentence.
    pub(super) fn hold_ms(&self, finished: bool) -> u32 {
        let (complete, unfinished) = match self.style {
            PauseStyle::Fast => (1500, 3500),
            PauseStyle::Natural => (2000, 5000),
            PauseStyle::Patient => (3500, 7000),
        };
        if finished { complete } else { unfinished }
    }

    /// In automatic mode a pause proposes a snapshot, never a commit. Keep
    /// the live floor and all audio until the matching inference returns.
    pub(super) fn defer_endpoint(&mut self) {
        self.defer = true;
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn confirmed(&self) -> bool {
        self.confirmed
    }

    pub(super) fn pending_voice(&self) -> bool {
        // Don't settle a snapshot over a soft restart while the next analysis
        // frame is filling. A stationary room or hiss must not block it forever.
        let minimum = if self.live && self.confirmed {
            self.cfg.quiet_speech()
        } else {
            self.cfg.soft_continuation()
        };
        let energy = super::wav::rms(&self.leftover);
        !self.leftover.is_empty()
            && energy > minimum.max(self.noise_floor * self.cfg.energy_ratio)
            && !self.stationary_room(energy)
            && !self.loud_noise(energy)
            && (self.leftover.len() < self.frame_samples / 4 || speech_like(&self.leftover))
    }

    pub(super) fn candidate(&self) -> Vec<f32> {
        if self.voiced_ms == 0 {
            return Vec::new();
        }
        self.segment[..self.endpoint_keep()].to_vec()
    }

    /// Uncommitted audio for a local recognition preview; never advances the endpoint.
    pub(super) fn preview_audio(&self) -> &[f32] {
        &self.segment
    }

    /// Include pre-roll and measure both speech boundaries on the model clock.
    pub(super) fn keyword_candidate(&self) -> Option<(&[f32], f32, f32, u32)> {
        (self.confirmed_speech() && self.speech_ms() <= 1500.0).then(|| {
            (
                self.segment.as_slice(),
                (self.onset_ms / 1000.0) as f32,
                ((self.segment_ms - self.silence_ms as f64) / 1000.0) as f32,
                self.silence_ms,
            )
        })
    }

    /// Give a short address a fast endpoint without shortening pauses in longer requests.
    pub(super) fn short_address_paused(&self) -> bool {
        self.confirmed_speech() && self.speech_ms() <= 1050.0 && self.silence_ms >= 360
    }

    pub(super) fn finish_at_limit(&mut self) -> Vec<EndpointerEvent> {
        let mut events = Vec::new();
        self.finalize_segment(&mut events);
        events
    }

    /// Level a frame must exceed to start speech without a neural vote.
    pub(super) fn onset_threshold(&self) -> f32 {
        self.cfg
            .min_threshold
            .max(self.noise_floor * self.cfg.energy_ratio)
    }

    pub(super) fn recently_voiced(&self) -> bool {
        self.recent_voice
    }

    /// Whether a segment is in progress (speech was detected and has not yet ended).
    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    /// A playback gate uses an output-relative threshold, independent of the room calibration.
    /// Only speech-like frames count: above the threshold with a zero-crossing rate below that
    /// of broadband noise (clatter, rustle, hiss). Such noise frames neither count nor reset an
    /// onset, so a fricative inside real speech does not restart it. One quiet frame is allowed
    /// between voiced frames, but an onset whose voiced share drops below two thirds restarts,
    /// so intermittent clicks or taps never add up to a confirmation.
    pub(super) fn playback_onset(&mut self, frame: &[f32], threshold: f32) -> bool {
        let rms = super::wav::rms(frame);
        if rms > threshold {
            if !speech_like(frame) {
                return false;
            }
            self.barge_voiced_ms = self.barge_voiced_ms.saturating_add(self.cfg.frame_ms);
            self.barge_span_ms = self.barge_span_ms.saturating_add(self.cfg.frame_ms);
            self.barge_rms_sum += rms;
            self.barge_gap = false;
        } else {
            self.barge_span_ms = self.barge_span_ms.saturating_add(self.cfg.frame_ms);
            if self.barge_gap || self.barge_voiced_ms * 3 < self.barge_span_ms * 2 {
                self.barge_voiced_ms = 0;
                self.barge_span_ms = 0;
                self.barge_rms_sum = 0.0;
            }
            self.barge_gap = true;
        }
        self.barge_voiced_ms >= PLAYBACK_ONSET_MS
    }

    /// Mean RMS and duration of the voiced frames in the current playback onset.
    pub(super) fn playback_onset_level(&self) -> (f32, u32) {
        let frames = (self.barge_voiced_ms / self.cfg.frame_ms.max(1)).max(1);
        (self.barge_rms_sum / frames as f32, self.barge_voiced_ms)
    }

    /// Feed newly captured samples; returns ordered partial/segment events.
    pub fn push(&mut self, samples: &[f32]) -> Vec<EndpointerEvent> {
        let mut events = Vec::new();
        let frame = self.frame_samples;
        let mut offset = 0;
        if !self.leftover.is_empty() {
            let fill = (frame - self.leftover.len()).min(samples.len());
            self.leftover.extend_from_slice(&samples[..fill]);
            offset = fill;
            if self.leftover.len() < frame {
                return events;
            }
            let carried = std::mem::take(&mut self.leftover);
            self.process_frame(&carried, &mut events);
            self.leftover = carried;
            self.leftover.clear();
        }
        while offset + frame <= samples.len() {
            self.process_frame(&samples[offset..offset + frame], &mut events);
            offset += frame;
        }
        self.leftover.extend_from_slice(&samples[offset..]);
        events
    }

    /// End the stream; returns a trailing committed segment if one is pending.
    pub fn flush(&mut self) -> Vec<EndpointerEvent> {
        let mut events = Vec::new();
        self.finish_calibration(&mut events);
        if self.in_speech && !self.leftover.is_empty() {
            self.segment.extend_from_slice(&self.leftover);
            self.segment_ms += self.leftover.len() as f64 * 1000.0 / self.cfg.sample_rate as f64;
        }
        self.leftover.clear();
        if self.in_speech && self.committable() {
            let keep = self.endpoint_keep();
            events.push(EndpointerEvent::Segment(self.segment[..keep].to_vec()));
        }
        self.reset();
        events
    }

    fn stationary_room(&self, energy: f32) -> bool {
        self.room_run
            .is_some_and(|(base, ms)| ms >= 450 && (energy - base).abs() <= base * 0.1)
    }

    /// Sustained sound that is not speech (music, clatter) must not hold a turn
    /// open. Quiet restarts stay exempt, ahead of the neural votes.
    fn loud_noise(&self, energy: f32) -> bool {
        self.noise_ms >= LOUD_NOISE_MS && energy > self.cfg.min_threshold * 2.0
    }

    fn process_frame(&mut self, frame: &[f32], events: &mut Vec<EndpointerEvent>) {
        if let Some(held) = &mut self.calibration {
            held.push(frame.to_vec());
            if held.len() as u32 * self.cfg.frame_ms >= self.cfg.calibrate_ms {
                self.finish_calibration(events);
            }
            return;
        }
        let energy = super::wav::rms(frame);
        // A soft continuation must invalidate a pending result before neural votes accrue.
        #[cfg(feature = "voice")]
        let speech_evidence = self.speech_gate.as_mut().map(|gate| gate.push(frame));
        #[cfg(not(feature = "voice"))]
        let speech_evidence: Option<bool> = None;
        // Neural evidence can rescue a soft onset even when calibration
        // included speech. Without it the adaptive room gate still applies.
        let minimum = if self.live && speech_evidence == Some(true) {
            self.cfg.min_threshold.min(self.cfg.quiet_speech())
        } else if self.live && self.confirmed {
            self.cfg.min_threshold.min(self.cfg.soft_continuation())
        } else {
            self.cfg.min_threshold
        };
        let threshold = if speech_evidence == Some(true) {
            minimum
        } else {
            minimum.max(self.noise_floor * self.cfg.energy_ratio)
        };
        let speech_like = speech_like(frame);
        // After onset the energy gate alone can mistake a new steady hum for
        // endless speech. Don't raise the floor across a quiet restart: require
        // sustained negative votes and a narrow band around a fixed reference.
        self.room_run = if self.confirmed
            && self.defer
            && speech_evidence == Some(false)
            && speech_like
            && energy > threshold
            && energy <= self.cfg.min_threshold * 2.0
        {
            let (base, ms) = self
                .room_run
                .filter(|(base, _)| (energy - base).abs() <= base * 0.1)
                .unwrap_or((energy, 0));
            Some((base, ms + self.cfg.frame_ms))
        } else {
            None
        };
        match speech_evidence {
            Some(true) => self.noise_ms = 0,
            Some(false)
                if self.confirmed && self.defer && energy > self.cfg.min_threshold * 2.0 =>
            {
                self.noise_ms = self.noise_ms.saturating_add(self.cfg.frame_ms);
            }
            _ => {}
        }
        // Neither kind of rejected sound is speech or part of the room estimate.
        let stationary = self.stationary_room(energy) || self.loud_noise(energy);
        let voiced = speech_like
            && energy > threshold
            && !stationary
            && (self.in_speech || speech_evidence != Some(false));
        if voiced {
            self.revision += 1;
        }
        // Broadband noise neither counts as speech nor raises the threshold for speech.
        if speech_like && !voiced && !stationary {
            // Startup speech can pin the room estimate too high. Recover in
            // a typical pause without learning elevated noise any faster.
            let weight = if self.live && energy < self.noise_floor {
                (5.0 * self.cfg.floor_attack).min(1.0)
            } else {
                self.cfg.floor_attack
            };
            self.noise_floor = self.noise_floor * (1.0 - weight) + energy * weight;
        }
        if !self.in_speech {
            if voiced {
                self.begin_segment(frame, speech_evidence == Some(true));
            } else {
                self.pre_roll.push(frame);
            }
            return;
        }
        // Retain both edges of a long pause, including soft onsets, without
        // displacing earlier words from the eight-second model context.
        if voiced
            && self.defer
            && self.confirmed
            && self.silence_ms > self.cfg.end_silence_ms.max(600)
        {
            let drop = ((self.silence_ms - 600) as usize * self.cfg.sample_rate as usize) / 1000;
            let end = self
                .segment
                .len()
                .saturating_sub(self.cfg.sample_rate as usize * 300 / 1000);
            self.segment.drain(end.saturating_sub(drop)..end);
            self.segment_ms -= f64::from(self.silence_ms - 600);
        }
        self.segment.extend_from_slice(frame);
        self.segment_ms += self.cfg.frame_ms as f64;
        if voiced {
            if self.confirmed {
                self.internal_pause_ms = self.internal_pause_ms.max(self.silence_ms);
            }
            self.silence_ms = 0;
            self.voiced_ms += self.cfg.frame_ms;
        } else {
            self.silence_ms += self.cfg.frame_ms;
        }
        if self.live {
            let first_confirmation = !self.confirmed && self.committable();
            self.confirmed |= first_confirmation;
            if voiced {
                self.voice_run_ms += self.cfg.frame_ms;
                // A single tap must not bring back the indicator after a quiet pause.
                self.recent_voice |=
                    first_confirmation || (self.confirmed && self.voice_run_ms >= 60);
            } else {
                self.voice_run_ms = 0;
                self.recent_voice &= self.silence_ms < 150;
            }
        }
        if self.silence_ms >= self.cfg.end_silence_ms && !(self.defer && self.confirmed) {
            self.finalize_segment(events);
            return;
        }
        if self.segment_ms >= self.cfg.max_segment_ms as f64 && (!self.live || voiced) {
            // Pause-free long speech: commit what we have and continue a fresh segment.
            events.push(EndpointerEvent::Segment(std::mem::take(&mut self.segment)));
            self.segment_ms = 0.0;
            self.onset_ms = 0.0;
            self.silence_ms = 0;
            self.voiced_ms = 0;
        }
    }

    fn begin_segment(&mut self, onset: &[f32], neural_onset: bool) {
        self.in_speech = true;
        self.segment.clear();
        self.pre_roll.copy_into(&mut self.segment);
        self.onset_ms = self.segment.len() as f64 * 1000.0 / self.cfg.sample_rate as f64;
        // The gate votes over 128 ms. Count the contiguous speech-like lead-in
        // it just verified, not arbitrary pre-roll or only post-vote samples.
        // Otherwise even a 210 ms reply can miss a 200 ms speech minimum.
        let lead_ms = if neural_onset {
            let frames = self
                .segment
                .rchunks_exact(self.frame_samples)
                .take((VOTE_WINDOW_MS / self.cfg.frame_ms.max(1)) as usize)
                .take_while(|frame| {
                    super::wav::rms(frame) > self.cfg.quiet_speech() && speech_like(frame)
                })
                .count();
            frames as u32 * self.cfg.frame_ms
        } else {
            0
        };
        self.onset_ms -= f64::from(lead_ms);
        self.segment.extend_from_slice(onset);
        self.pre_roll.reset();
        self.silence_ms = 0;
        self.internal_pause_ms = 0;
        self.voiced_ms = lead_ms + self.cfg.frame_ms;
        self.voice_run_ms = self.voiced_ms;
        self.segment_ms = self.segment.len() as f64 * 1000.0 / self.cfg.sample_rate as f64;
    }

    /// Use a low percentile so one startup dropout cannot erase the room estimate.
    /// Cap it to preserve loud opening speech, then replay the held frames.
    fn finish_calibration(&mut self, events: &mut Vec<EndpointerEvent>) {
        let Some(held) = self.calibration.take() else {
            return;
        };
        let mut levels: Vec<_> = held
            .iter()
            .filter(|frame| speech_like(frame))
            .map(|frame| super::wav::rms(frame))
            .filter(|level| level.is_finite())
            .collect();
        self.noise_floor = if levels.is_empty() {
            0.0
        } else {
            let low = levels.len() / 5;
            let (_, floor, _) = levels.select_nth_unstable_by(low, f32::total_cmp);
            floor.min(self.cfg.max_calibrated_floor)
        };
        for frame in &held {
            self.process_frame(frame, events);
        }
    }

    /// Voiced duration of the current segment: pre-roll and trailing silence excluded, so a click
    /// after a quiet stretch is not mistaken for speech.
    fn speech_ms(&self) -> f64 {
        self.segment_ms - self.silence_ms as f64 - self.onset_ms
    }

    /// Long enough to be speech, counting both its span and the frames actually voiced, so
    /// noise that only flickers over the threshold is not committed.
    fn committable(&self) -> bool {
        let min = self.cfg.min_speech_ms;
        self.speech_ms() >= f64::from(min) && self.voiced_ms >= min
    }

    fn finalize_segment(&mut self, events: &mut Vec<EndpointerEvent>) {
        if self.committable() || (self.live && self.confirmed && self.voiced_ms > 0) {
            let keep = self.endpoint_keep();
            self.segment.truncate(keep);
            events.push(EndpointerEvent::Segment(std::mem::take(&mut self.segment)));
        }
        self.in_speech = false;
        self.confirmed = false;
        self.room_run = None;
        self.recent_voice = false;
        self.voice_run_ms = 0;
        self.segment.clear();
        self.silence_ms = 0;
        self.voiced_ms = 0;
        self.segment_ms = 0.0;
        self.onset_ms = 0.0;
    }

    /// Samples to keep when committing on silence: drop most trailing silence but leave a short
    /// tail so the final word is not cut.
    fn endpoint_keep(&self) -> usize {
        let tail_ms = self.silence_ms.min(120);
        let drop_ms = self.silence_ms.saturating_sub(tail_ms);
        let drop = (self.cfg.sample_rate as u64 * drop_ms as u64 / 1000) as usize;
        self.segment.len().saturating_sub(drop)
    }

    fn reset(&mut self) {
        self.in_speech = false;
        self.confirmed = false;
        self.room_run = None;
        self.recent_voice = false;
        self.voice_run_ms = 0;
        self.segment.clear();
        self.pre_roll.reset();
        self.silence_ms = 0;
        self.voiced_ms = 0;
        self.calibration = (self.cfg.calibrate_ms > 0).then(Vec::new);
        self.segment_ms = 0.0;
        self.onset_ms = 0.0;
        self.noise_floor = if self.live {
            0.0
        } else {
            self.cfg.min_threshold
        };
    }
}

/// Voiced speech needed to confirm talk-over during playback.
const PLAYBACK_ONSET_MS: u32 = 300;
/// Well past the longest run the speech detector rejects inside real speech.
const LOUD_NOISE_MS: u32 = 450;
/// Sign changes per sample above which a frame reads as broadband noise. White noise sits near
/// 0.5; voiced speech, whose energy is below a few kHz, sits well under 0.2 at 16 kHz.
const MAX_SPEECH_ZCR: f32 = 0.3;

fn speech_like(frame: &[f32]) -> bool {
    zero_crossing_rate(frame) <= MAX_SPEECH_ZCR
}

/// Sign changes per sample around the frame mean, so a DC offset is not read as silence.
fn zero_crossing_rate(frame: &[f32]) -> f32 {
    if frame.len() < 2 {
        return 0.0;
    }
    let mean = frame.iter().sum::<f32>() / frame.len() as f32;
    let crossings = frame
        .windows(2)
        .filter(|pair| (pair[0] - mean >= 0.0) != (pair[1] - mean >= 0.0))
        .count();
    crossings as f32 / (frame.len() - 1) as f32
}

#[cfg(test)]
mod tests;
