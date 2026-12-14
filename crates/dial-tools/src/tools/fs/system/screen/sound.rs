//! What a replay sound was: classifier labels plus plain measurements of the waveform.
//!
//! Two independent sources describe each stretch of replay sound:
//!
//! - a classifier names it ("door bell", "dog bark", "typing") with a confidence from 0 to 1.
//!   Desktop builds on macOS register Apple's built-in on-device classifier ([`set_classifier`]),
//!   which needs no download and sends nothing off the machine. On any platform the explicit
//!   `sys://screen/sound/<anchor>` view can instead run an installed adapter named by
//!   `DIAL_REPLAY_SOUND_CLASSIFIER`, after the user approves it ([`classify_external`]);
//! - [`measure`] reads length, level, pulses, pitch and noisiness straight from the samples, so a
//!   model can reason about a sound with no classifier at all, and check a label against it.
//!
//! Labels are guesses; measurements describe the waveform, not what made it.
use super::AUDIO_RATE;
use crate::runtime::process::{self, Policy};
use crate::tools::integrations::ext::ToolContext;
use crate::voice::wav;
use serde::Deserialize;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Classifier results for one stretch of a clip, in clip-relative milliseconds, best label first.
#[derive(Clone, Debug, PartialEq)]
pub struct LabelWindow {
    pub start_ms: u64,
    pub end_ms: u64,
    pub labels: Vec<(String, f32)>,
}

/// Labels a clip of 16 kHz mono PCM. Returned windows may run past the clip's end.
pub type Classifier = fn(&[i16]) -> Result<Vec<LabelWindow>, String>;

static CLASSIFIER: OnceLock<(Classifier, &'static str)> = OnceLock::new();

/// Register the platform's on-device classifier, named for the model (first registration wins).
pub fn set_classifier(classifier: Classifier, name: &'static str) {
    let _ = CLASSIFIER.set((classifier, name));
}

pub(super) fn built_in() -> Option<(Classifier, &'static str)> {
    CLASSIFIER.get().copied()
}

/// Confidence below which a label is not reported.
const MIN_CONFIDENCE: f32 = 0.3;
/// Labels shown for one sound.
const SHOWN_LABELS: usize = 3;
/// Labels that mean words a speech recognizer can transcribe.
const SPEECH_LABELS: &[&str] = &[
    "speech",
    "shout",
    "yell",
    "whispering",
    "singing",
    "rapping",
    "children_shouting",
];
/// A speech label at least this confident sends a stretch to the speech recognizer.
const SPEECH_CONFIDENCE: f32 = 0.4;

/// The strongest labels across windows overlapping `from_ms..to_ms`, each at its best confidence.
pub(super) fn labels_between(
    windows: &[LabelWindow],
    from_ms: u64,
    to_ms: u64,
) -> Vec<(String, f32)> {
    let mut best: Vec<(String, f32)> = Vec::new();
    for window in windows
        .iter()
        .filter(|w| w.start_ms < to_ms.max(from_ms + 1) && w.end_ms > from_ms)
    {
        for (id, confidence) in &window.labels {
            match best.iter_mut().find(|(known, _)| known == id) {
                Some((_, kept)) => *kept = kept.max(*confidence),
                None => best.push((id.clone(), *confidence)),
            }
        }
    }
    best.retain(|(_, confidence)| *confidence >= MIN_CONFIDENCE);
    best.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    best.truncate(SHOWN_LABELS);
    best
}

pub(super) fn is_speech(labels: &[(String, f32)]) -> bool {
    labels
        .iter()
        .any(|(id, c)| *c >= SPEECH_CONFIDENCE && SPEECH_LABELS.contains(&id.as_str()))
}

/// `door bell 0.60, music 0.48`, or `None` when nothing was confident.
pub(super) fn label_text(labels: &[(String, f32)]) -> Option<String> {
    (!labels.is_empty()).then(|| {
        labels
            .iter()
            .map(|(id, c)| format!("{} {c:.2}", id.replace('_', " ")))
            .collect::<Vec<_>>()
            .join(", ")
    })
}

/// A copy of `samples` that keeps only `spans` (sample ranges) and ends with a second of silence,
/// so each sound is classified on its own and the final partial window is still analysed.
pub(super) fn masked(samples: &[i16], spans: &[(usize, usize)]) -> Vec<i16> {
    let mut out = vec![0; samples.len() + AUDIO_RATE as usize];
    for &(from, to) in spans {
        let to = to.min(samples.len());
        if from < to {
            out[from..to].copy_from_slice(&samples[from..to]);
        }
    }
    out
}

/// A clip followed by a second of silence (see [`masked`]).
pub(super) fn padded(samples: &[i16]) -> Vec<i16> {
    masked(samples, &[(0, samples.len())])
}

const MAX_WINDOWS: usize = 4096;
const MAX_LABELS: usize = 8;
const MAX_LABEL_CHARS: usize = 48;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    version: u64,
    windows: Vec<RawWindow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWindow {
    start_ms: u64,
    end_ms: u64,
    labels: Vec<RawLabel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLabel {
    id: String,
    confidence: f64,
}

/// Parse classifier output: `{"version":1,"windows":[{"start_ms":0,"end_ms":1000,
/// "labels":[{"id":"door_bell","confidence":0.6}]}]}`. Offsets are clip-relative; windows that
/// start past `duration_ms` (the silence [`padded`] adds) are dropped and the rest clamped to it.
/// Label ids are untrusted text: anything but letters, digits, spaces, `_`, `-` and `'` is
/// removed and they are shortened, so they cannot carry instructions.
pub fn parse_windows(bytes: &[u8], duration_ms: u64) -> Result<Vec<LabelWindow>, String> {
    let response: Response = serde_json::from_slice(bytes).map_err(|error| {
        format!(
            "invalid sound classifier response JSON/schema at line {}, column {}",
            error.line(),
            error.column()
        )
    })?;
    if response.version != 1 {
        return Err("unsupported sound classifier response version; expected 1".into());
    }
    if response.windows.len() > MAX_WINDOWS {
        return Err(format!(
            "sound classifier returned more than {MAX_WINDOWS} windows"
        ));
    }
    let mut windows = Vec::new();
    for raw in response.windows {
        if raw.start_ms >= raw.end_ms {
            return Err("sound classifier window is empty or reversed".into());
        }
        if raw.start_ms >= duration_ms {
            continue;
        }
        let mut labels: Vec<(String, f32)> = raw
            .labels
            .into_iter()
            .filter(|label| label.confidence.is_finite())
            .map(|label| {
                let id: String = label
                    .id
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '\''))
                    .take(MAX_LABEL_CHARS)
                    .collect::<String>()
                    .trim()
                    .to_lowercase();
                (id, label.confidence.clamp(0.0, 1.0) as f32)
            })
            .filter(|(id, _)| !id.is_empty())
            .collect();
        labels.sort_by(|a, b| b.1.total_cmp(&a.1));
        labels.truncate(MAX_LABELS);
        windows.push(LabelWindow {
            start_ms: raw.start_ms,
            end_ms: raw.end_ms.min(duration_ms),
            labels,
        });
    }
    windows.sort_by_key(|w| (w.start_ms, w.end_ms));
    Ok(windows)
}

const MAX_OUTPUT: usize = 1 << 20;

/// Run the user's installed classifier adapter after explicit confirmation. Same contract as the
/// diarizer: an absolute executable with no arguments reads mono 16 kHz PCM16LE RIFF/WAV on stdin
/// through EOF and writes one [`parse_windows`] JSON object on stdout.
pub(super) fn classify_external(
    ctx: &ToolContext<'_>,
    program: &Path,
    samples: &[i16],
    tracks: &str,
    cancel: &AtomicBool,
) -> Result<Vec<LabelWindow>, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("sound classification cancelled".into());
    }
    let duration_ms = samples.len() as u64 * 1000 / u64::from(AUDIO_RATE);
    if !program.is_absolute() || !crate::platform::fs::is_executable(program) {
        return Err(
            "DIAL_REPLAY_SOUND_CLASSIFIER must name an absolute path to an installed executable"
                .into(),
        );
    }
    #[cfg(windows)]
    if !program
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err("DIAL_REPLAY_SOUND_CLASSIFIER must name an .exe on Windows".into());
    }
    super::super::super::audio::authorize(
        ctx,
        "read",
        &format!(
            "Send {duration_ms} ms of captured replay audio ({tracks}) to the configured sound classifier {program:?}? It runs outside Dial's shell sandbox; only approve a trusted offline program."
        ),
    )
    .map_err(|error| error.to_string())?;
    let pcm: Vec<_> = samples
        .iter()
        .map(|&sample| f32::from(sample) / if sample < 0 { 32768.0 } else { 32767.0 })
        .collect();
    let input = wav::encode_pcm16(&pcm, wav::SAMPLE_RATE);
    let timeout = Duration::from_secs(120);
    let policy = Policy {
        fail_on_output_limit: true,
        ..Policy::bounded(timeout, MAX_OUTPUT)
    };
    let mut output = process::run_with_policy(
        Command::new(program),
        Some(input),
        policy,
        cancel,
        &mut |_, _| {},
    )?;
    if !output.success() {
        // The adapter's diagnostics are untrusted and can contain captured audio data.
        output.stderr.clear();
        return Err(output.failure("replay sound classifier", timeout));
    }
    if output.output_incomplete {
        return Err("replay sound classifier output was incomplete".into());
    }
    parse_windows(&output.stdout, duration_ms)
}

/// Plain measurements of one sound.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Acoustic {
    /// From the first to the last audible 20 ms frame.
    pub secs: f32,
    pub peak_db: f32,
    /// Separate bursts, with gaps of at least 60 ms between them.
    pub pulses: usize,
    /// Mean time from one burst's start to the next, when there are several.
    pub interval: Option<f32>,
    pub regular: bool,
    /// Time from the first audible frame to near full level.
    pub onset_ms: u32,
    pub tone: Tone,
    /// Strongest frequency and spectral centroid, in Hz.
    pub dominant_hz: f32,
    pub centroid_hz: f32,
    pub contour: Option<Contour>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    /// A clear pitch: beeps, chimes, whistles, sustained notes.
    Tonal,
    /// Pitch over noise: voices, most instruments and many alerts.
    Mixed,
    /// No clear pitch: hiss, wind, applause, typing, crashes.
    Noisy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Contour {
    Rising,
    Falling,
    Steady,
}

const FRAME: usize = AUDIO_RATE as usize / 50;
const FFT: usize = 1024;
const MAX_SPECTRA: usize = 48;
const LOW_HZ: f32 = 80.0;
const HIGH_HZ: f32 = 7600.0;

/// Measure a sound; `None` when it is silent.
pub(super) fn measure(samples: &[i16]) -> Option<Acoustic> {
    let rate = AUDIO_RATE as f32;
    let levels: Vec<f32> = samples
        .chunks(FRAME)
        .map(|frame| {
            (frame
                .iter()
                .map(|&s| (f32::from(s) / 32768.0).powi(2))
                .sum::<f32>()
                / frame.len() as f32)
                .sqrt()
        })
        .collect();
    let loudest = levels.iter().copied().fold(0.0, f32::max);
    if loudest < 0.001 {
        return None;
    }
    let gate = (loudest * 0.2).max(0.002);
    let active: Vec<bool> = levels.iter().map(|&level| level >= gate).collect();
    let first = active.iter().position(|&a| a)?;
    let last = active.iter().rposition(|&a| a)?;
    let peak = samples
        .iter()
        .map(|&s| f32::from(s).abs())
        .fold(0.0, f32::max)
        / 32768.0;
    // Bursts: active runs, joining gaps shorter than three frames.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (index, &on) in active.iter().enumerate() {
        if !on {
            continue;
        }
        match runs.last_mut() {
            Some((_, end)) if index - *end <= 3 => *end = index,
            _ => runs.push((index, index)),
        }
    }
    let starts: Vec<f32> = runs
        .iter()
        .map(|(start, _)| *start as f32 * FRAME as f32 / rate)
        .collect();
    let gaps: Vec<f32> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let interval = (!gaps.is_empty()).then(|| gaps.iter().sum::<f32>() / gaps.len() as f32);
    let regular = interval.is_some_and(|mean| {
        gaps.len() >= 2 && gaps.iter().all(|gap| (gap - mean).abs() <= mean * 0.25)
    });
    let first_run_peak = levels[runs[0].0..=runs[0].1]
        .iter()
        .copied()
        .fold(0.0, f32::max);
    let rise = levels[first..]
        .iter()
        .position(|&level| level >= first_run_peak * 0.7)
        .unwrap_or(0);
    let spectrum = Spectrum::of(samples, &levels, gate);
    let flatness = spectrum.flatness();
    let tone = if flatness < 0.1 {
        Tone::Tonal
    } else if flatness < 0.35 {
        Tone::Mixed
    } else {
        Tone::Noisy
    };
    let contour = (tone != Tone::Noisy && spectrum.peaks.len() >= 4).then(|| {
        let third = spectrum.peaks.len() / 3;
        let early = median(&spectrum.peaks[..third.max(1)]);
        let late = median(&spectrum.peaks[spectrum.peaks.len() - third.max(1)..]);
        if late > early * 1.12 {
            Contour::Rising
        } else if late < early / 1.12 {
            Contour::Falling
        } else {
            Contour::Steady
        }
    });
    Some(Acoustic {
        secs: (last + 1 - first) as f32 * FRAME as f32 / rate,
        peak_db: 20.0 * peak.max(1e-6).log10(),
        pulses: runs.len(),
        interval,
        regular,
        onset_ms: (rise * FRAME * 1000 / AUDIO_RATE as usize) as u32,
        tone,
        dominant_hz: spectrum.dominant_hz(),
        centroid_hz: spectrum.centroid_hz(),
        contour,
    })
}

fn median(values: &[f32]) -> f32 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted[sorted.len() / 2]
}

fn hz(value: f32) -> String {
    if value < 1000.0 {
        format!("{:.0} Hz", value.round())
    } else {
        format!("{:.1} kHz", value / 1000.0)
    }
}

impl Acoustic {
    /// One line, e.g. `0.8 s; 3 pulses about 0.30 s apart; tonal, a clear pitch near 1.0 kHz,
    /// steady; sharp onset; loud (peak -6 dBFS)`.
    pub fn describe(&self) -> String {
        let mut parts = vec![if self.secs < 0.1 {
            format!("{:.0} ms", self.secs * 1000.0)
        } else {
            format!("{:.1} s", self.secs)
        }];
        match (self.pulses, self.interval) {
            (1, _) if self.secs < 0.15 => parts.push("a single click or tap".into()),
            (1, _) => parts.push("one continuous sound".into()),
            (n, Some(gap)) if self.regular => {
                parts.push(format!("{n} pulses about {gap:.2} s apart"))
            }
            (n, _) => parts.push(format!("{n} irregular bursts")),
        }
        let pitch = match self.tone {
            Tone::Tonal => format!("tonal, a clear pitch near {}", hz(self.dominant_hz)),
            Tone::Mixed => format!(
                "pitched over noise, strongest near {}",
                hz(self.dominant_hz)
            ),
            Tone::Noisy => format!(
                "noise-like with no clear pitch, energy centred near {}",
                hz(self.centroid_hz)
            ),
        };
        parts.push(match self.contour {
            Some(Contour::Rising) => format!("{pitch}, rising"),
            Some(Contour::Falling) => format!("{pitch}, falling"),
            Some(Contour::Steady) if self.tone == Tone::Tonal => format!("{pitch}, steady"),
            _ => pitch,
        });
        if self.onset_ms <= 20 {
            parts.push("sharp onset".into());
        } else if self.onset_ms >= 150 {
            parts.push(format!("fades in over {} ms", self.onset_ms));
        }
        let loudness = match self.peak_db {
            db if db > -6.0 => "very loud",
            db if db > -20.0 => "loud",
            db if db > -35.0 => "moderate",
            _ => "quiet",
        };
        parts.push(format!("{loudness} (peak {:.0} dBFS)", self.peak_db));
        parts.join("; ")
    }
}

/// Mean power spectrum over the audible part, and the strongest frequency of each analysed slice.
struct Spectrum {
    power: Vec<f32>,
    peaks: Vec<f32>,
}

impl Spectrum {
    fn of(samples: &[i16], levels: &[f32], gate: f32) -> Self {
        let mut power = vec![0.0f32; FFT / 2];
        let mut peaks = Vec::new();
        let hann: Vec<f32> = (0..FFT)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FFT as f32).cos())
            .collect();
        // A sound shorter than one transform is analysed zero-padded.
        let span = samples.len().saturating_sub(FFT);
        let step = (span / MAX_SPECTRA).max(FFT / 2);
        let (low, high) = (bin(LOW_HZ), bin(HIGH_HZ));
        let mut at = 0;
        loop {
            let centre = (at + FFT / 2).min(samples.len().saturating_sub(1)) / FRAME;
            if levels.get(centre).is_some_and(|&level| level >= gate) {
                let mut re: Vec<f32> = (0..FFT)
                    .map(|i| samples.get(at + i).map_or(0.0, |&s| f32::from(s) / 32768.0) * hann[i])
                    .collect();
                let mut im = vec![0.0; FFT];
                fft(&mut re, &mut im);
                let mut best = (0.0, low);
                for k in 0..FFT / 2 {
                    let p = re[k] * re[k] + im[k] * im[k];
                    power[k] += p;
                    if (low..=high).contains(&k) && p > best.0 {
                        best = (p, k);
                    }
                }
                peaks.push(freq(best.1));
            }
            if at >= span {
                break;
            }
            at = (at + step).min(span);
        }
        Self { power, peaks }
    }

    fn band(&self) -> impl Iterator<Item = (usize, f32)> + '_ {
        (bin(LOW_HZ)..=bin(HIGH_HZ)).map(|k| (k, self.power[k]))
    }

    /// Geometric over arithmetic mean power: near 0 for a pure tone, near 1 for white noise.
    fn flatness(&self) -> f32 {
        let (mut logs, mut sum, mut n) = (0.0f64, 0.0f64, 0.0f64);
        for (_, p) in self.band() {
            let p = f64::from(p) + 1e-12;
            logs += p.ln();
            sum += p;
            n += 1.0;
        }
        if sum <= 1e-9 {
            return 1.0;
        }
        ((logs / n).exp() / (sum / n)) as f32
    }

    fn dominant_hz(&self) -> f32 {
        freq(
            self.band()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(0, |(k, _)| k),
        )
    }

    fn centroid_hz(&self) -> f32 {
        let (weighted, total) = self
            .band()
            .fold((0.0, 0.0), |(w, t), (k, p)| (w + freq(k) * p, t + p));
        if total > 0.0 { weighted / total } else { 0.0 }
    }
}

fn bin(hz: f32) -> usize {
    (hz * FFT as f32 / AUDIO_RATE as f32).round() as usize
}

fn freq(bin: usize) -> f32 {
    bin as f32 * AUDIO_RATE as f32 / FFT as f32
}

/// In-place iterative radix-2 FFT; `re.len()` must be a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -2.0 * std::f32::consts::PI / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (sin, cos) = (angle * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cos - im[b] * sin;
                let ti = re[b] * sin + im[b] * cos;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests;
