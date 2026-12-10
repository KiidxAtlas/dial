//! Opt-in adapter for an already installed, trusted offline system-audio diarizer.
//!
//! The absolute executable takes no arguments. It reads mono 16 kHz PCM16LE RIFF/WAV on stdin
//! through EOF and writes one JSON object on stdout, e.g.
//! `{"version":1,"turns":[{"start_ms":0,"end_ms":900,"speaker":42}]}`.
//! Integer offsets are clip-relative, half-open milliseconds. Overlaps are allowed and retained.
//! IDs are anonymous and clip-local. Dial does not install, download, or sandbox the executable.

use super::super::super::audio;
use crate::runtime::process::{self, Policy};
use crate::tools::integrations::ext::ToolContext;
use crate::voice::wav;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::Path,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const MAX_TURNS: usize = 128;
const MAX_OUTPUT: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct SpeakerTurn {
    pub start_ms: u64,
    pub end_ms: u64,
    /// One-based anonymous label, consistent only within this clip.
    pub speaker: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    version: u64,
    turns: Vec<RawTurn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTurn {
    start_ms: u64,
    end_ms: u64,
    speaker: u64,
}

pub(super) fn diarize(
    ctx: &ToolContext<'_>,
    program: &Path,
    samples: &[i16],
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<Vec<SpeakerTurn>, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("replay diarization cancelled".into());
    }
    let max_samples = crate::config::replay::MAX_SECONDS as usize * wav::SAMPLE_RATE as usize;
    if samples.len() > max_samples {
        return Err("replay diarization clip exceeds the maximum replay history".into());
    }
    let duration_ms = samples.len() as u64 * 1000 / u64::from(wav::SAMPLE_RATE);
    if duration_ms == 0 {
        return Ok(Vec::new());
    }
    if !program.is_absolute() || !crate::platform::fs::is_executable(program) {
        return Err(
            "DIAL_REPLAY_DIARIZER must name an absolute path to an installed executable".into(),
        );
    }
    // Rust hands Windows batch files to cmd.exe. Require a real executable instead.
    #[cfg(windows)]
    if !program
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err("DIAL_REPLAY_DIARIZER must name an .exe on Windows".into());
    }

    audio::authorize(
        ctx,
        "read",
        &format!(
            "Send {duration_ms} ms of captured system audio (not the microphone track) to the configured diarizer {program:?}? It runs outside Dial's shell sandbox; only approve a trusted offline program."
        ),
    )
    .map_err(|error| error.to_string())?;

    // Match wav::to_i16's asymmetric scale to preserve the captured PCM values exactly.
    let pcm: Vec<_> = samples
        .iter()
        .map(|&sample| f32::from(sample) / if sample < 0 { 32768.0 } else { 32767.0 })
        .collect();
    let wav = wav::encode_pcm16(&pcm, wav::SAMPLE_RATE);
    let timeout = timeout.clamp(Duration::from_millis(1), Duration::from_secs(300));
    let policy = Policy {
        fail_on_output_limit: true,
        ..Policy::bounded(timeout, MAX_OUTPUT)
    };
    let mut output = process::run_with_policy(
        Command::new(program),
        Some(wav),
        policy,
        cancel,
        &mut |_, _| {},
    )?;
    if !output.success() {
        // The wrapper's diagnostic stream is untrusted and can contain captured audio data.
        output.stderr.clear();
        return Err(output.failure("replay diarizer", timeout));
    }
    if output.output_incomplete {
        return Err("replay diarizer output was incomplete".into());
    }
    parse_response(&output.stdout, duration_ms)
}

fn parse_response(bytes: &[u8], duration_ms: u64) -> Result<Vec<SpeakerTurn>, String> {
    let mut response: Response = serde_json::from_slice(bytes).map_err(|error| {
        format!(
            "invalid replay diarizer response JSON/schema at line {}, column {}",
            error.line(),
            error.column()
        )
    })?;
    if response.version != 1 {
        return Err("unsupported replay diarizer response version; expected 1".into());
    }
    if response.turns.len() > MAX_TURNS {
        return Err(format!(
            "replay diarizer returned more than {MAX_TURNS} turns; request a shorter replay window"
        ));
    }
    if response
        .turns
        .iter()
        .any(|turn| turn.start_ms >= turn.end_ms || turn.end_ms > duration_ms)
    {
        return Err(
            "replay diarizer timestamp is empty, reversed, or outside the captured clip".into(),
        );
    }
    response
        .turns
        .sort_by_key(|turn| (turn.start_ms, turn.end_ms));
    let mut speakers = BTreeMap::new();
    Ok(response
        .turns
        .into_iter()
        .map(|turn| {
            let next = speakers.len() + 1;
            let speaker = *speakers.entry(turn.speaker).or_insert(next);
            SpeakerTurn {
                start_ms: turn.start_ms,
                end_ms: turn.end_ms,
                speaker,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests;
