//! Playback reference and talk-over onset detection for the continuous listener.
mod reference;

use super::endpointer::{Endpointer, EndpointerConfig};
use reference::Reference;
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(all(feature = "voice", target_os = "macos"))]
pub(super) mod macos;

/// Playback PCM in the listener's sample rate, plus clip diagnostics.
#[derive(Default)]
pub struct PlaybackEnvelope {
    reference: Mutex<Reference>,
    samples: AtomicU64,
    rate: AtomicU32,
    underruns: AtomicU32,
}

impl PlaybackEnvelope {
    pub(super) fn start_reference(&self, at: Instant) {
        self.reference
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .start(at);
    }

    pub(super) fn subtract_echo(&self, mic: &mut [f32], at: Instant) -> Option<f32> {
        self.reference
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .subtract(mic, at)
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
        // Forward each read immediately, including a short prefix on a stalled stream.
        // Retain the same complete samples for matching, even across odd-byte reads.
        envelope.start_reference(Instant::now());
        let complete = len & !1;
        if complete > 0 {
            append_pcm(&frame[..complete], false, 1, STREAM_RATE, envelope);
        }
        writer.write_all(&frame[start..len])?;
        frame.copy_within(complete..len, 0);
        len -= complete;
        started.get_or_insert_with(Instant::now);
        total += n as u64;
        envelope.set_length(total / 2, STREAM_RATE);
    }
}

fn append_pcm(
    bytes: &[u8],
    big_endian: bool,
    channels: usize,
    rate: u32,
    envelope: &PlaybackEnvelope,
) {
    let mut mono = Vec::with_capacity(bytes.len() / (channels * 2));
    for frame in bytes.chunks_exact(channels * 2) {
        let sum: f32 = frame
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| {
                let sample = if big_endian {
                    i16::from_be_bytes(pair)
                } else {
                    i16::from_le_bytes(pair)
                };
                f32::from(sample) / 32768.0
            })
            .sum();
        mono.push(sum / channels as f32);
    }
    envelope
        .reference
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .append(&mono, rate);
}

/// Inspect the same PCM WAV/AIFF that the external player will receive.
pub(super) fn file_envelope(path: &std::path::Path, envelope: &PlaybackEnvelope) {
    use std::io::{BufReader, Read, Seek, SeekFrom};
    let _ = (|| -> std::io::Result<()> {
        let mut file = BufReader::new(std::fs::File::open(path)?);
        let mut header = [0u8; 12];
        file.read_exact(&mut header)?;
        let ai = match (&header[..4], &header[8..]) {
            (b"RIFF", b"WAVE") => false,
            (b"FORM", b"AIFF" | b"AIFC") => true,
            _ => return Ok(()),
        };
        let aifc = &header[8..] == b"AIFC";
        let mut big_endian = ai;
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
                    if aifc {
                        let mut codec = [0; 4];
                        if len < 22 {
                            return Ok(());
                        }
                        file.read_exact(&mut codec)?;
                        pcm16 &= matches!(&codec, b"NONE" | b"twos" | b"sowt");
                        big_endian = &codec != b"sowt";
                    }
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
                    if !(8_000..=192_000).contains(&rate) || channels > 32 {
                        return Ok(());
                    }
                    let stride = usize::from(channels) * 2;
                    envelope.set_length(len / stride as u64, rate);
                    // Do not use a truncated reference: it would leave later audio ungated.
                    if len > 16 * 1024 * 1024 {
                        return Ok(());
                    }
                    let mut pcm = vec![0; len as usize];
                    file.read_exact(&mut pcm)?;
                    for frame in pcm.chunks((960 / stride) * stride) {
                        append_pcm(frame, big_endian, usize::from(channels), rate, envelope);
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

pub(super) const FRAME: usize = 480; // 30 ms at 16 kHz
const PREROLL: usize = FRAME * 24; // 420 ms before the 300 ms decision window

/// Confirms speech over playback: 300 ms of voiced frames above the echo threshold. On
/// confirmation it hands over everything retained (pre-roll and the rest of the chunk), so the
/// first word is kept.
pub(super) struct Onset {
    endpointer: Endpointer,
    retained: VecDeque<f32>,
    frame: Vec<f32>,
}

impl Onset {
    pub(super) fn new() -> Self {
        Self {
            endpointer: Endpointer::new(EndpointerConfig::default()),
            retained: VecDeque::with_capacity(PREROLL),
            frame: Vec::with_capacity(FRAME),
        }
    }

    pub(super) fn push(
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

#[cfg(test)]
mod tests;
