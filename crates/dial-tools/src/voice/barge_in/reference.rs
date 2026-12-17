//! Playback PCM in capture's time base. External players have no exposed playout
//! clock; correlate against a bounded window rather than assuming pipes or process
//! launch are in sync with the microphone.
use super::super::wav::{Resampler, SAMPLE_RATE, rms};
use std::time::Instant;

// Includes process startup, player buffering, recorder buffering and room delay.
const BACK: usize = SAMPLE_RATE as usize * 2;
const AHEAD: usize = SAMPLE_RATE as usize / 5;
const MIN_COHERENCE_SQUARED: f32 = 0.16;
const LOCK_COHERENCE_SQUARED: f32 = 0.72;
const FLOOR: f32 = 0.012;

#[derive(Default)]
pub(super) struct Reference {
    started: Option<Instant>,
    pcm: Vec<f32>,
    resampler: Option<Resampler>,
    // Expected reference sample at the start of the next contiguous mic frame.
    next: Option<i64>,
}

impl Reference {
    pub(super) fn start(&mut self, at: Instant) {
        self.started.get_or_insert(at);
    }

    pub(super) fn append(&mut self, pcm: &[f32], rate: u32) {
        self.resampler
            .get_or_insert_with(|| Resampler::new(rate, SAMPLE_RATE))
            .process(pcm, &mut self.pcm);
    }

    /// Return None before we have a usable reference. Otherwise subtract the best
    /// gain/delay fit, including a nearby reflection, and return the residual gate.
    pub(super) fn subtract(&mut self, mic: &mut [f32], at: Instant) -> Option<f32> {
        let started = self.started?;
        if self.pcm.is_empty() {
            return None;
        }
        let predicted = self.next.take();
        if mic.is_empty() || rms(mic) < FLOOR {
            return Some(FLOOR);
        }
        let elapsed = at.saturating_duration_since(started);
        let end = (elapsed.as_secs_f64() * f64::from(SAMPLE_RATE)) as i64;
        let center = end - mic.len() as i64;
        let first = (center - BACK as i64).max(1 - mic.len() as i64);
        let last = (center + AHEAD as i64).min(self.pcm.len() as i64 - 1);
        if first > last {
            return Some(residual_gate(mic, 0.0));
        }
        let mut window = vec![0.0; (last - first) as usize + mic.len()];
        let start = first.max(0) as usize;
        let stop = (last + mic.len() as i64).min(self.pcm.len() as i64) as usize;
        let offset = (start as i64 - first) as usize;
        window[offset..offset + stop - start].copy_from_slice(&self.pcm[start..stop]);

        let max = (last - first) as usize;
        let mut removed = 0.0_f32;
        // Prefer continuity over a coincidental match to the near-end voice in a
        // different part of the reply. Reacquire on stalls or a changed path.
        let tracked = predicted
            .filter(|p| (first..=last).contains(p))
            .and_then(|p| {
                let pos = (p - first) as usize;
                fit(
                    mic,
                    &window,
                    pos.saturating_sub(2)..=(pos + 2).min(max),
                    1,
                    LOCK_COHERENCE_SQUARED,
                )
            });
        let mut path = tracked.or_else(|| fit(mic, &window, 0..=max, 24, MIN_COHERENCE_SQUARED));
        for primary in [true, false] {
            let Some((pos, gain)) = path else { break };
            let reference = &window[pos..pos + mic.len()];
            removed = removed.max(gain.abs() * rms(reference));
            for (sample, echo) in mic.iter_mut().zip(reference) {
                *sample -= gain * echo;
            }
            if !primary {
                break;
            }
            self.next = Some(first + pos as i64 + mic.len() as i64);
            // Require stronger evidence for a reflection: during double talk the
            // residual may already be the user, not another copy of playback.
            if rms(mic) < FLOOR {
                break;
            }
            let reflection = SAMPLE_RATE as usize * 25 / 1000;
            let range = pos.saturating_sub(reflection)..=(pos + reflection).min(max);
            path = fit(mic, &window, range, 8, 0.40);
        }
        Some(residual_gate(mic, removed))
    }
}

fn residual_gate(mic: &[f32], removed: f32) -> f32 {
    // A low crossing rate alone also admits mains hum and mechanical rumble.
    // Compare differences over two short, coprime lags to avoid blind spots
    // at higher harmonics. At 70 Hz the sum of 4 sin²(π * Hz * lag / rate)
    // for lags 16 and 23 is about 0.58. Don't classify short tails.
    if mic.len() >= super::FRAME {
        let power: f32 = mic.iter().map(|s| s * s).sum();
        let slope = |lag: usize| {
            mic.iter()
                .zip(&mic[lag..])
                .map(|(a, b)| (b - a).powi(2))
                .sum::<f32>()
        };
        if slope(16) + slope(23) < 0.58 * power {
            return f32::INFINITY;
        }
    }
    FLOOR.max(removed * 0.10)
}

fn fit(
    mic: &[f32],
    window: &[f32],
    range: std::ops::RangeInclusive<usize>,
    stride: usize,
    min_coherence: f32,
) -> Option<(usize, f32)> {
    let (first, last) = (*range.start(), *range.end());
    let score = |pos: usize, stride: usize| {
        let far = &window[pos..pos + mic.len()];
        let (mut dot, mut power) = mic
            .iter()
            .zip(far)
            .step_by(stride)
            .fold((0.0, 0.0), |(dot, power), (m, r)| {
                (dot + m * r, power + r * r)
            });
        // Include the last sample in the coarse pass as well. Otherwise a window
        // partially beyond the end of a clip can tie a fully supported window.
        if !(mic.len() - 1).is_multiple_of(stride) {
            let i = mic.len() - 1;
            dot += mic[i] * far[i];
            power += far[i] * far[i];
        }
        // Don't fit silence or boost a tiny reference into a loud signal.
        let gain = if power > 1e-8 {
            (dot / power).clamp(-4.0, 4.0)
        } else {
            0.0
        };
        (2.0 * gain * dot - gain * gain * power, gain)
    };
    // Decimate samples, not candidate delays: even a one-sample offset can
    // decorrelate consonants or broadband playback. Refine at full rate.
    let coarse = range
        .map(|p| (p, score(p, stride).0))
        .max_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    let (pos, removed, gain) = (coarse.saturating_sub(4).max(first)..=(coarse + 4).min(last))
        .map(|p| {
            let (removed, gain) = score(p, 1);
            (p, removed, gain)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let power: f32 = mic.iter().map(|m| m * m).sum();
    (removed > power * min_coherence).then_some((pos, gain))
}
