//! The only automatic turn admission policy. No model download or remote fallback here.
use super::{VoiceEnv, wav};
use crate::runtime::json_transport::{JsonProcess, execution_deadline};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Complete,
    Hold,
    Noise,
}

/// Scoped to one live listener or dictation. Dictation moves successive
/// candidates through different scoped threads, but only one is active.
pub(super) struct Detector<'a> {
    env: &'a VoiceEnv,
    worker: Mutex<Option<JsonProcess>>,
}

impl<'a> Detector<'a> {
    pub(super) fn new(env: &'a VoiceEnv) -> Self {
        Self {
            env,
            worker: Mutex::new(None),
        }
    }

    /// Best effort on the recognition thread, never on the capture thread.
    /// A missing or failed installation is reported on the first real check.
    pub(super) fn prewarm(&mut self) {
        self.worker = Mutex::new(start(self.env).ok());
    }

    pub(super) fn evaluate(&self, pieces: &[Vec<f32>], abort: &AtomicBool) -> Result<Decision> {
        let skip = pieces
            .iter()
            .map(Vec::len)
            .sum::<usize>()
            .saturating_sub(8 * wav::SAMPLE_RATE as usize);
        let pcm: Vec<_> = pieces
            .iter()
            .flatten()
            .skip(skip)
            .flat_map(|x| x.to_le_bytes())
            .collect();
        self.infer(json!({"audio": STANDARD.encode(pcm)}), abort)
    }

    /// Text can veto an acoustic completion but cannot promote a held turn.
    pub(super) fn confirm(&self, text: &str, abort: &AtomicBool) -> Result<Decision> {
        let verdict = self.infer(json!({"text": text}), abort)?;
        Ok(conversational_veto(text, verdict))
    }

    fn infer(&self, request: Value, abort: &AtomicBool) -> Result<Decision> {
        let mut slot = self
            .worker
            .lock()
            .map_err(|_| anyhow::anyhow!("turn worker unavailable"))?;
        let cancelled = || abort.load(Ordering::Acquire);
        ensure!(!cancelled(), "speech input was cancelled");
        // Put back only a healthy worker after a matching, validated response.
        // A failed request is never replayed or mistaken for a later turn.
        if !slot.as_mut().is_some_and(JsonProcess::alive) {
            *slot = Some(start(self.env)?);
        }
        let mut worker = slot.take().expect("worker started above");
        let text = request.get("text").is_some();
        let value = worker
            .request_yieldable(
                request,
                execution_deadline(Duration::from_secs(15)),
                || Ok(()),
                cancelled,
                0,
                |_| Err("unexpected turn callback".into()),
            )
            .map_err(anyhow::Error::msg)?
            .ok_or_else(|| anyhow::anyhow!("speech input was cancelled"))?;
        ensure!(!cancelled(), "speech input was cancelled");
        let decision = classify(value, text)?;
        *slot = Some(worker);
        Ok(decision)
    }
}

/// A second, stricter test for local live speech after an extended pause.
/// A model hold needs a sentence boundary, not just the absence of a veto.
pub(super) fn finished_sentence(text: &str) -> bool {
    let text = text.trim_end_matches(['"', '”', '’', ')']);
    if !text.ends_with(['.', '?', '!', '。', '？', '！']) || text.ends_with("..") {
        return false;
    }
    let body = text
        .trim_end_matches(['.', '?', '!', '。', '？', '！'])
        .trim_end();
    let Some(last) = body.split_whitespace().next_back() else {
        return false;
    };
    last.chars().any(char::is_alphanumeric)
        && conversational_veto(body, Decision::Complete) == Decision::Complete
        && !matches!(
            last.to_ascii_lowercase().as_str(),
            "and"
                | "or"
                | "but"
                | "because"
                | "so"
                | "if"
                | "then"
                | "to"
                | "with"
                | "for"
                | "of"
                | "the"
                | "a"
                | "an"
                | "like"
                | "er"
                | "hmm"
        )
}

/// A recognizer can punctuate a hesitation as a complete sentence. Only veto
/// explicit continuation cues: a hold waits for new speech, not a timer.
fn conversational_veto(text: &str, verdict: Decision) -> Decision {
    if verdict != Decision::Complete {
        return verdict;
    }
    let mut words = text
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '.' | ',' | '…' | '-' | '—'))
        .split_whitespace()
        .rev()
        .take(2)
        .map(str::to_ascii_lowercase);
    let last = words.next();
    let previous = words.next();
    match (previous.as_deref(), last.as_deref()) {
        (_, Some("um" | "uh" | "umm" | "uhh"))
        | (Some(_), Some("and" | "but" | "because"))
        | (Some("i"), Some("mean"))
        | (Some("want" | "like" | "need" | "you"), Some("to")) => Decision::Hold,
        _ => verdict,
    }
}

const PYTHON: &str = if cfg!(windows) {
    "runtime/Scripts/python.exe"
} else {
    "runtime/bin/python"
};

pub(super) fn installed(env: &VoiceEnv) -> bool {
    let root = env.user_dir.join("voice/turn-v3.2");
    let python = root.join(PYTHON);
    root.is_absolute()
        && python.is_file()
        && root.join("text.onnx").is_file()
        && root.join("tokenizer.json").is_file()
        && root.join("turn.onnx").is_file()
        && root.join("vad.onnx").is_file()
}

fn start(env: &VoiceEnv) -> Result<JsonProcess> {
    ensure!(
        installed(env),
        "local turn detection unavailable; run python3 scripts/setup-turn.py from Dial with uv installed"
    );
    let root = env.user_dir.join("voice/turn-v3.2");
    let mut command = Command::new(root.join(PYTHON));
    command
        .args(["-I", "-c", include_str!("turn.py")])
        .arg(root);
    JsonProcess::start(command, Default::default()).map_err(anyhow::Error::msg)
}

fn classify(value: Value, text: bool) -> Result<Decision> {
    if !text && value == "noise" {
        return Ok(Decision::Noise);
    }
    let probability = value
        .as_f64()
        .ok_or_else(|| anyhow::anyhow!("invalid turn result"))? as f32;
    ensure!(
        (0.0..=1.0).contains(&probability),
        "invalid turn probability"
    );
    // Require positive audio evidence; veto when the transcript model
    // favors continuation with at least 60% confidence.
    let threshold = if text { 0.4 } else { 0.5 };
    Ok(if probability > threshold {
        Decision::Complete
    } else {
        Decision::Hold
    })
}
