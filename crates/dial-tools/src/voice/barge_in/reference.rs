//! Playback PCM in capture's time base. External players have no exposed playout
//! clock; correlate against a bounded window rather than assuming pipes or process
//! launch are in sync with the microphone.
use super::super::wav::{Resampler, SAMPLE_RATE, rms};
use std::time::Instant;

// Includes process startup, player buffering, recorder buffering and room delay.
const BACK: usize = SAMPLE_RATE as usize * 2;
const AHEAD: usize = SAMPLE_RATE as usize / 5;
const STEP: usize = 4;
const MIN_COHERENCE_SQUARED: f32 = 0.16;

#[derive(Default)]
pub(super) struct Reference {
    started: Option<Instant>,
    pcm: Vec<f32>,
    resampler: Option<Resampler>,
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
    pub(super) fn subtract(&self, mic: &mut [f32], at: Instant) -> Option<f32> {
        let started = self.started?;
        if self.pcm.is_empty() {
            return None;
        }
        if mic.is_empty() || rms(mic) < 0.012 {
            return Some(0.012);
        }
        let elapsed = at.saturating_duration_since(started);
        let end = (elapsed.as_secs_f64() * f64::from(SAMPLE_RATE)) as i64;
        let center = end - mic.len() as i64;
        let first = (center - BACK as i64).max(1 - mic.len() as i64);
        let last = (center + AHEAD as i64).min(self.pcm.len() as i64 - 1);
        if first > last {
            return Some(0.012);
        }
        let mut window = vec![0.0; (last - first) as usize + mic.len()];
        let start = first.max(0) as usize;
        let stop = (last + mic.len() as i64).min(self.pcm.len() as i64) as usize;
        let offset = (start as i64 - first) as usize;
        window[offset..offset + stop - start].copy_from_slice(&self.pcm[start..stop]);

        let max = (last - first) as usize;
        let mut removed = 0.0_f32;
        let mut range = 0..=max;
        for _ in 0..2 {
            let Some((pos, gain)) = fit(mic, &window, range) else {
                break;
            };
            let reference = &window[pos..pos + mic.len()];
            removed = removed.max(gain.abs() * rms(reference));
            for (sample, echo) in mic.iter_mut().zip(reference) {
                *sample -= gain * echo;
            }
            // Only fit a nearby reflection after the primary path, not an arbitrary
            // second part of the clip that might happen to resemble the user.
            let reflection = SAMPLE_RATE as usize * 25 / 1000;
            range = pos.saturating_sub(reflection)..=(pos + reflection).min(max);
        }
        Some(0.012_f32.max(removed * 0.10))
    }
}

fn fit(
    mic: &[f32],
    window: &[f32],
    range: std::ops::RangeInclusive<usize>,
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
    let coarse = range
        .step_by(STEP)
        .map(|p| (p, score(p, 8).0))
        .max_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    let (pos, removed, gain) = (coarse.saturating_sub(STEP).max(first)..=(coarse + STEP).min(last))
        .map(|p| {
            let (removed, gain) = score(p, 1);
            (p, removed, gain)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let power: f32 = mic.iter().map(|m| m * m).sum();
    (removed > power * MIN_COHERENCE_SQUARED).then_some((pos, gain))
}
