use super::*;
use crate::voice::wav::rms;

const RATE: usize = 16_000;

/// Deterministic white noise at about `level` RMS.
fn noise(len: usize, level: f32) -> Vec<f32> {
    let mut seed = 0x2545_f491_u32;
    (0..len)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * level * 3f32.sqrt()
        })
        .collect()
}

#[test]
fn steady_noise_is_removed() {
    let input = noise(RATE * 3, 0.02);
    let out = Denoiser::new().process(&input);
    // Skip the first second, where the noise is still being learned.
    let (before, after) = (rms(&input[RATE..]), rms(&out[RATE..]));
    assert!(after < before * 0.2, "{before} -> {after}");
}

#[test]
fn chunk_boundaries_do_not_change_the_output_and_its_length_is_kept() {
    let input = noise(RATE / 2 + 77, 0.05);
    let whole = {
        let mut denoiser = Denoiser::new();
        let mut out = denoiser.process(&input);
        out.extend(denoiser.finish());
        out
    };
    let mut denoiser = Denoiser::new();
    let mut pieces = Vec::new();
    for chunk in input.chunks(333) {
        pieces.extend(denoiser.process(chunk));
    }
    pieces.extend(denoiser.finish());
    assert_eq!(whole, pieces);
    // Everything fed in comes out, plus the padding that flushed the delay.
    assert!(whole.len() >= input.len() + FRAME, "{}", whole.len());
}

#[test]
fn a_bad_sample_does_not_poison_later_audio() {
    let mut denoiser = Denoiser::new();
    denoiser.process(&[f32::NAN, f32::INFINITY]);
    let out = denoiser.process(&noise(RATE, 0.02));
    assert!(out.iter().all(|sample| sample.is_finite()));
}

/// The resampling pair alone: speech-band tones pass at their level.
#[test]
fn the_band_limiting_filters_keep_speech_frequencies() {
    for hz in [200.0, 1000.0, 3000.0, 6000.0] {
        let (mut up, mut down) = (LowPass::new(), LowPass::new());
        let mut out = Vec::new();
        for n in 0..RATE {
            let sample = (std::f32::consts::TAU * hz * n as f32 / RATE as f32).sin();
            for i in 0..RATIO {
                let input = if i == 0 { sample * RATIO as f32 } else { 0.0 };
                let filtered = down.push(up.push(input));
                if i == 0 {
                    out.push(filtered);
                }
            }
        }
        let level = rms(&out[1000..]) * 2f32.sqrt();
        assert!((0.97..1.03).contains(&level), "{hz} Hz: {level}");
    }
}
