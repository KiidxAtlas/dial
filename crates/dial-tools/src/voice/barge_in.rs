//! Monitor a single playback, handing the very same capture to dictation on confirmation.
use super::{
    VoiceEnv,
    capture::{Capture, Chunk},
    dictation::{self, EndRule, Level},
    endpointer::{Endpointer, EndpointerConfig},
    stt, wav,
};
#[cfg(all(feature = "voice", target_os = "macos"))]
use crate::config::voice::CaptureChoice;
use anyhow::Result;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

#[cfg(all(feature = "voice", target_os = "macos"))]
mod macos;

/// Maximum short-time RMS sent to the player so far. External players don't expose a
/// playout clock, so use a peak envelope (not a guessed alignment to the microphone).
/// It also meters the clip for playback diagnostics: its length in samples once known
/// (streams: received so far), its sample rate, and estimated stream underruns.
#[derive(Default)]
pub struct PlaybackEnvelope {
    peak: AtomicU32,
    samples: AtomicU64,
    rate: AtomicU32,
    underruns: AtomicU32,
}

impl PlaybackEnvelope {
    pub(super) fn observe(&self, rms: f32) {
        self.peak
            .fetch_max(rms.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    fn threshold(&self) -> f32 {
        let peak = f32::from_bits(self.peak.load(Ordering::Relaxed));
        // Unknown/encoded audio uses a conservative reference. These are not AEC gains;
        // loud speakers or microphone AGC can invalidate the assumed acoustic attenuation.
        0.065_f32.max(if peak == 0.0 { 0.30 } else { peak } * 0.55)
    }

    fn set_length(&self, samples: u64, rate: u32) {
        self.samples.store(samples, Ordering::Relaxed);
        self.rate.store(rate, Ordering::Relaxed);
    }

    /// Samples per channel in the clip and their rate, when the format is linear PCM.
    /// For a streamed clip this counts samples received so far.
    pub fn clip_samples(&self) -> Option<(u64, u32)> {
        let rate = self.rate.load(Ordering::Relaxed);
        (rate > 0).then(|| (self.samples.load(Ordering::Relaxed), rate))
    }

    /// Times a streamed clip fell behind real time (estimated from the wall clock, so the
    /// player's own buffering can hide a short one).
    pub fn underruns(&self) -> u32 {
        self.underruns.load(Ordering::Relaxed)
    }
}

/// Why talk-over was confirmed: the mean RMS of the voiced frames, the threshold they cleared,
/// and how long they lasted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BargeTrigger {
    pub rms: f32,
    pub threshold: f32,
    pub voiced_ms: u32,
}

const STREAM_RATE: u32 = 24_000;
/// How far a stream may fall behind the wall clock before it counts as an underrun.
const UNDERRUN_SLACK: Duration = Duration::from_millis(50);

pub(super) fn copy_pcm(
    reader: &mut impl std::io::Read,
    writer: &mut impl std::io::Write,
    envelope: &PlaybackEnvelope,
) -> std::io::Result<u64> {
    let mut frame = [0u8; 1440]; // 30 ms of 24 kHz s16le
    let mut len = 0;
    let mut total = 0;
    let mut started: Option<Instant> = None;
    let mut behind = false;
    envelope.set_length(0, STREAM_RATE);
    loop {
        let n = match reader.read(&mut frame[len..]) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            return Ok(total);
        }
        if let Some(started) = started {
            let sent = Duration::from_secs_f64(total as f64 / f64::from(STREAM_RATE * 2));
            let late = started.elapsed() > sent + UNDERRUN_SLACK;
            if late && !behind {
                envelope.underruns.fetch_add(1, Ordering::Relaxed);
            }
            behind = late;
        }
        let start = len;
        len += n;
        if len == frame.len() {
            observe_pcm(&frame, false, envelope);
            len = 0;
        }
        writer.write_all(&frame[start..start + n])?;
        started.get_or_insert_with(Instant::now);
        total += n as u64;
        envelope.set_length(total / 2, STREAM_RATE);
    }
}

fn observe_pcm(bytes: &[u8], big_endian: bool, envelope: &PlaybackEnvelope) {
    let mean = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| {
            let pair = [s[0], s[1]];
            let sample = if big_endian {
                i16::from_be_bytes(pair)
            } else {
                i16::from_le_bytes(pair)
            };
            (f32::from(sample) / 32768.0).powi(2)
        })
        .sum::<f32>()
        / (bytes.len() / 2).max(1) as f32;
    envelope.observe(mean.sqrt());
}

/// Inspect linear PCM WAV/AIFF before starting the player. Unknown codecs retain
/// the conservative fallback; this is deliberately not an audio decoder.
pub(super) fn file_envelope(path: &std::path::Path, envelope: &PlaybackEnvelope) {
    use std::io::{BufReader, Read, Seek, SeekFrom};
    let _ = (|| -> std::io::Result<()> {
        let mut file = BufReader::new(std::fs::File::open(path)?);
        let mut header = [0u8; 12];
        file.read_exact(&mut header)?;
        let ai = match (&header[..4], &header[8..]) {
            (b"RIFF", b"WAVE") => false,
            (b"FORM", b"AIFF") => true,
            _ => return Ok(()),
        };
        let number = |bytes: [u8; 4]| {
            if ai {
                u32::from_be_bytes(bytes)
            } else {
                u32::from_le_bytes(bytes)
            }
        };
        let mut pcm16 = false;
        let mut channels = 1;
        let mut rate = 0;
        for _ in 0..64 {
            let mut chunk = [0; 8];
            file.read_exact(&mut chunk)?;
            let len = number([chunk[4], chunk[5], chunk[6], chunk[7]]);
            let next = file.stream_position()? + u64::from(len) + u64::from(len % 2);
            match (&chunk[..4], ai) {
                (b"fmt ", false) if len >= 16 => {
                    let mut format = [0; 16];
                    file.read_exact(&mut format)?;
                    pcm16 = format[..2] == [1, 0] && format[14..] == [16, 0];
                    channels = u16::from_le_bytes([format[2], format[3]]).max(1);
                    rate = u32::from_le_bytes([format[4], format[5], format[6], format[7]]);
                }
                (b"COMM", true) if len >= 18 => {
                    let mut format = [0; 18];
                    file.read_exact(&mut format)?;
                    pcm16 = format[6..8] == [0, 16];
                    channels = u16::from_be_bytes([format[0], format[1]]).max(1);
                    rate = aiff_rate(format[8..18].try_into().expect("ten bytes"));
                }
                (b"data", false) | (b"SSND", true) if pcm16 => {
                    let mut len = u64::from(len);
                    if ai {
                        let mut offset = [0; 8];
                        file.read_exact(&mut offset)?;
                        let skip = number([offset[0], offset[1], offset[2], offset[3]]);
                        len = len.saturating_sub(8 + u64::from(skip));
                        file.seek_relative(i64::from(skip))?;
                    }
                    if rate > 0 {
                        envelope.set_length(len / 2 / u64::from(channels), rate);
                    }
                    // Bound inspection; very long files fall back rather than estimating from a prefix.
                    if len > 16 * 1024 * 1024 {
                        return Ok(());
                    }
                    let mut frame = [0; 960];
                    while len >= 2 {
                        let n = len.min(frame.len() as u64) as usize;
                        file.read_exact(&mut frame[..n])?;
                        observe_pcm(&frame[..n], ai, envelope);
                        len -= n as u64;
                    }
                    break;
                }
                _ => {}
            }
            file.seek(SeekFrom::Start(next))?;
        }
        Ok(())
    })();
}

/// AIFF stores its sample rate as an 80-bit IEEE extended float.
fn aiff_rate(bytes: [u8; 10]) -> u32 {
    let exponent = i32::from(u16::from_be_bytes([bytes[0], bytes[1]]) & 0x7fff) - 16383;
    let mantissa = u64::from_be_bytes(bytes[2..].try_into().expect("eight bytes"));
    if !(0..32).contains(&exponent) {
        return 0;
    }
    (mantissa >> (63 - exponent)) as u32
}

const FRAME: usize = 480; // 30 ms at 16 kHz
const PREROLL: usize = FRAME * 24; // 420 ms before the 300 ms decision window

struct Onset {
    endpointer: Endpointer,
    retained: VecDeque<f32>,
    frame: Vec<f32>,
}

impl Onset {
    fn new() -> Self {
        Self {
            endpointer: Endpointer::new(EndpointerConfig::default()),
            retained: VecDeque::with_capacity(PREROLL),
            frame: Vec::with_capacity(FRAME),
        }
    }

    fn push(
        &mut self,
        mut samples: &[f32],
        threshold: f32,
        voice_allowed: bool,
    ) -> Option<(Vec<f32>, BargeTrigger)> {
        let threshold = if voice_allowed {
            threshold
        } else {
            f32::INFINITY
        };
        while !samples.is_empty() {
            let (next, remaining) = samples.split_at(samples.len().min(FRAME - self.frame.len()));
            samples = remaining;
            let excess = (self.retained.len() + next.len()).saturating_sub(PREROLL);
            self.retained.drain(..excess);
            self.retained.extend(next);
            self.frame.extend_from_slice(next);
            if self.frame.len() != FRAME {
                continue;
            }
            let confirmed = self.endpointer.playback_onset(&self.frame, threshold);
            self.frame.clear();
            if confirmed {
                let (rms, voiced_ms) = self.endpointer.playback_onset_level();
                // Don't drop the unread rest of this recorder chunk at the handoff.
                self.retained.extend(samples);
                let trigger = BargeTrigger {
                    rms,
                    threshold,
                    voiced_ms,
                };
                return Some((self.retained.drain(..).collect(), trigger));
            }
        }
        None
    }
}

fn detect(
    rx: &Receiver<Chunk>,
    playback_ended: &AtomicBool,
    cancel: &AtomicBool,
    mut gate: impl FnMut() -> (f32, bool),
) -> Option<(Vec<f32>, BargeTrigger)> {
    let mut onset = Onset::new();
    while !cancel.load(Ordering::SeqCst) && !playback_ended.load(Ordering::SeqCst) {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(Ok(samples)) => {
                let (threshold, voice_allowed) = gate();
                if let Some(pre_roll) = onset.push(&samples, threshold, voice_allowed) {
                    return Some(pre_roll);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            _ => break,
        }
    }
    None
}

pub(super) fn monitor(
    env: &VoiceEnv,
    envelope: &PlaybackEnvelope,
    playback_ended: &AtomicBool,
    playback_cancel: &AtomicBool,
    confirm: impl FnOnce(BargeTrigger) -> Option<Arc<AtomicBool>>,
    level: &mut dyn FnMut(Level),
) -> Option<Result<String>> {
    if playback_ended.load(Ordering::SeqCst) || playback_cancel.load(Ordering::SeqCst) {
        return None;
    }
    let backend = stt::resolve_backend(env).ok()?;
    #[cfg_attr(not(all(feature = "voice", target_os = "macos")), allow(unused_mut))]
    let mut config = std::borrow::Cow::Borrowed(&env.voice.stt);
    #[cfg(all(feature = "voice", target_os = "macos"))]
    let uses_default = config.capture != CaptureChoice::Command
        && config.capture_command.is_empty()
        && config.input_device.trim().is_empty();
    // A Bluetooth headset's microphone forces the headset into its hands-free profile,
    // degrading and clipping the reply being monitored. Listen through another microphone,
    // or skip barge-in for this playback when there is none.
    #[cfg(all(feature = "voice", target_os = "macos"))]
    if uses_default {
        match macos::monitor_input() {
            macos::MonitorInput::Default => {}
            macos::MonitorInput::Other(name) => config.to_mut().input_device = name,
            macos::MonitorInput::Unavailable => return None,
        }
    }
    let capture = Capture::start(&config, playback_ended).ok()?;
    #[cfg(all(feature = "voice", target_os = "macos"))]
    let native =
        (uses_default && config.input_device.trim().is_empty() && config_is_native(&capture.0))
            .then(macos::Detector::start)
            .flatten();
    let (pre_roll, trigger) = detect(&capture.1, playback_ended, playback_cancel, || {
        #[cfg(all(feature = "voice", target_os = "macos"))]
        if let Some(detector) = &native {
            return (0.012, detector.voice().unwrap_or(false));
        }
        (envelope.threshold(), true)
    })?;
    let abort = confirm(trigger)?;
    #[cfg(all(feature = "voice", target_os = "macos"))]
    drop(native);
    let source = capture.0.source().to_owned();
    debug_assert!(pre_roll.len() >= FRAME * 10 && wav::SAMPLE_RATE == 16_000);
    Some(dictation::record_capture(
        env,
        &backend,
        capture,
        &source,
        &pre_roll,
        &AtomicBool::new(false),
        &abort,
        EndRule::Silence,
        level,
    ))
}

#[cfg(all(feature = "voice", target_os = "macos"))]
fn config_is_native(capture: &Capture) -> bool {
    capture.is_native()
}

#[cfg(test)]
mod tests;
