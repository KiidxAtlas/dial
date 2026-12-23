//! Silent lead-in for the first clip after idle playback. Bluetooth sinks (and some other
//! power-saving outputs) drop roughly the first 100-300 ms of audio while the link wakes.
//! Clips that follow closely find the output already awake and play unpadded.
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

/// A clip that starts within this gap after the previous clip ended is back-to-back.
pub(super) const IDLE_AFTER: Duration = Duration::from_secs(1);
/// Upper bound on a configured lead-in, so a typo cannot delay every reply by seconds.
const MAX_LEAD_IN_MS: u32 = 1000;
/// Rate of the silent WAV played before file clips; common Bluetooth A2DP output rate.
const FILE_RATE: u32 = 44_100;

/// Whether the shared output has been idle. Playback is serialized per lane, but the terminal
/// read-out and live sessions share one output device, so this clock is process-wide.
#[derive(Debug, Default)]
pub(super) struct IdleClock {
    active: usize,
    last_end: Option<Instant>,
}

impl IdleClock {
    /// Start one clip and return the silence to play before it.
    pub(super) fn begin(&mut self, now: Instant, lead_in_ms: u32) -> Duration {
        let warm = self.active > 0
            || self
                .last_end
                .is_some_and(|end| now.saturating_duration_since(end) < IDLE_AFTER);
        self.active += 1;
        if warm {
            Duration::ZERO
        } else {
            Duration::from_millis(lead_in_ms.min(MAX_LEAD_IN_MS).into())
        }
    }

    pub(super) fn end(&mut self, now: Instant) {
        self.active = self.active.saturating_sub(1);
        self.last_end = Some(now);
    }
}

static CLOCK: Mutex<IdleClock> = Mutex::new(IdleClock {
    active: 0,
    last_end: None,
});

fn clock() -> std::sync::MutexGuard<'static, IdleClock> {
    CLOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Marks the output busy until dropped, when the clip (played, failed or cancelled) ends.
pub(super) struct Playing(());

impl Drop for Playing {
    fn drop(&mut self) {
        clock().end(Instant::now());
    }
}

pub(super) fn begin(lead_in_ms: u32) -> (Playing, Duration) {
    let lead_in = clock().begin(Instant::now(), lead_in_ms);
    (Playing(()), lead_in)
}

/// Mono signed 16-bit frames of silence covering `lead_in` at `rate`.
fn frames(lead_in: Duration, rate: u32) -> usize {
    (lead_in.as_secs_f64() * f64::from(rate)).round() as usize
}

/// Write a silent WAV beside a file clip, to play through the same player before it.
pub(super) fn silent_wav(dir: &Path, lead_in: Duration) -> io::Result<Option<PathBuf>> {
    if lead_in.is_zero() {
        return Ok(None);
    }
    let path = dir.join("lead-in.wav");
    let silence = vec![0.0; frames(lead_in, FILE_RATE)];
    std::fs::write(&path, crate::voice::wav::encode_pcm16(&silence, FILE_RATE))?;
    Ok(Some(path))
}

/// Write `lead_in` of silence to a raw s16le mono stream before its first source byte.
pub(super) fn write_silence(
    writer: &mut impl Write,
    rate: u32,
    lead_in: Duration,
) -> io::Result<()> {
    writer.write_all(&vec![0; frames(lead_in, rate) * 2])
}

#[cfg(test)]
mod tests;
