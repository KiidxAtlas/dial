//! Background noise suppression for 16 kHz microphone audio, using RNNoise.
//!
//! RNNoise works on 10 ms frames at 48 kHz, so samples are band-limited up by three and back
//! down. Output has the same length as the input overall, delayed by about 11 ms.
use nnnoiseless::DenoiseState;
use std::collections::VecDeque;

const RATIO: usize = 3;
/// 10 ms at 16 kHz.
const FRAME: usize = DenoiseState::FRAME_SIZE / RATIO;
const TAPS: usize = 63;
/// RNNoise expects samples in the 16-bit range.
const FULL_SCALE: f32 = 32768.0;

pub(in crate::voice) struct Denoiser {
    state: Box<DenoiseState<'static>>,
    up: LowPass,
    down: LowPass,
    /// Samples waiting for a full frame.
    pending: Vec<f32>,
}

impl Denoiser {
    pub(in crate::voice) fn new() -> Self {
        Self {
            state: DenoiseState::new(),
            up: LowPass::new(),
            down: LowPass::new(),
            pending: Vec::with_capacity(FRAME),
        }
    }

    /// Clean `samples`. Up to 10 ms is held back until its frame fills.
    pub(in crate::voice) fn process(&mut self, samples: &[f32]) -> Vec<f32> {
        let mut out = Vec::with_capacity(samples.len() + FRAME);
        for &sample in samples {
            self.pending
                .push(if sample.is_finite() { sample } else { 0.0 });
            if self.pending.len() == FRAME {
                self.frame(&mut out);
            }
        }
        out
    }

    /// Hand over everything still held back or delayed, padded with silence.
    pub(in crate::voice) fn finish(&mut self) -> Vec<f32> {
        let padding = vec![0.0; 3 * FRAME - self.pending.len()];
        self.process(&padding)
    }

    fn frame(&mut self, out: &mut Vec<f32>) {
        let mut wide = [0.0; DenoiseState::FRAME_SIZE];
        for (i, slot) in wide.iter_mut().enumerate() {
            // Zero-stuffing divides the level by the ratio; restore it here.
            let input = if i.is_multiple_of(RATIO) {
                self.pending[i / RATIO] * RATIO as f32 * FULL_SCALE
            } else {
                0.0
            };
            *slot = self.up.push(input);
        }
        self.pending.clear();
        let mut clean = [0.0; DenoiseState::FRAME_SIZE];
        self.state.process_frame(&mut clean, &wide);
        for (i, &sample) in clean.iter().enumerate() {
            let filtered = self.down.push(sample);
            if i.is_multiple_of(RATIO) {
                out.push(filtered / FULL_SCALE);
            }
        }
    }
}

/// Windowed-sinc filter at 48 kHz that keeps the band 16 kHz audio can hold.
struct LowPass {
    taps: [f32; TAPS],
    history: VecDeque<f32>,
}

impl LowPass {
    fn new() -> Self {
        const CUTOFF: f32 = 7_600.0 / 48_000.0;
        let mut taps = [0.0; TAPS];
        for (i, tap) in taps.iter_mut().enumerate() {
            let x = i as f32 - (TAPS / 2) as f32;
            let sinc = if x == 0.0 {
                2.0 * CUTOFF
            } else {
                (std::f32::consts::TAU * CUTOFF * x).sin() / (std::f32::consts::PI * x)
            };
            let phase = std::f32::consts::TAU * i as f32 / (TAPS - 1) as f32;
            *tap = sinc * (0.54 - 0.46 * phase.cos());
        }
        let sum: f32 = taps.iter().sum();
        taps.iter_mut().for_each(|tap| *tap /= sum);
        Self {
            taps,
            history: VecDeque::from(vec![0.0; TAPS]),
        }
    }

    fn push(&mut self, sample: f32) -> f32 {
        self.history.pop_front();
        self.history.push_back(sample);
        self.history
            .iter()
            .zip(&self.taps)
            .map(|(a, b)| a * b)
            .sum()
    }
}

#[cfg(test)]
mod tests;
