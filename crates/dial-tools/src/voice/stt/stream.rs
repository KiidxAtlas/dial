//! Live recognition only. Capture never waits on the model or this lock.
use super::{
    SttBackend, VoiceEnv, clean_transcript, language_or_auto, local_prompt, transcribe,
    transcribe_with_timeout,
};
use crate::runtime::json_transport::{JsonProcess, MAX_FRAME, execution_deadline};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) struct Stream {
    env: VoiceEnv,
    backend: SttBackend,
    python: Option<PathBuf>,
    glossary: Option<String>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    process: Option<JsonProcess>,
    preview_retry: Option<Instant>,
    // At most one draft, consumed only by an identical final in this utterance.
    draft: Option<(u64, Vec<f32>, String)>,
}

impl State {
    fn matching(&self, id: u64, audio: &[f32]) -> Option<&String> {
        let (turn, samples, text) = self.draft.as_ref()?;
        (*turn == id && samples == audio && !text.is_empty()).then_some(text)
    }
}

impl Stream {
    pub(crate) fn new(env: &VoiceEnv, backend: SttBackend) -> Self {
        let python = managed_python(env, &backend);
        let glossary = python
            .as_ref()
            .and_then(|_| glossary(&env.user_dir, &std::env::var("DIAL_VOICE_GLOSSARY").ok()?));
        Self {
            env: env.clone(),
            backend,
            python,
            glossary,
            state: Mutex::default(),
        }
    }

    pub(crate) fn resident(&self) -> bool {
        self.python.is_some()
    }

    pub(crate) fn local(&self) -> bool {
        self.backend != SttBackend::OpenAi
    }

    pub(crate) fn prewarm(&self) {
        if let Some(python) = &self.python
            && let Ok(mut state) = self.state.lock()
            && state.process.is_none()
        {
            state.process = start(python, &self.env).ok();
        }
    }

    /// Never interrupt a speculative decode. A busy worker can be retired on
    /// the next idle interval instead.
    pub(crate) fn release_idle(&self) {
        if let Ok(mut state) = self.state.try_lock() {
            *state = State::default();
        }
    }

    pub(crate) fn preview(
        &self,
        id: u64,
        audio: Vec<f32>,
        abort: &Arc<AtomicBool>,
    ) -> Result<String> {
        ensure!(self.local(), "remote previews are disabled");
        ensure!(!abort.load(Ordering::Acquire), "speech input was cancelled");
        // Never queue speculative work behind a final.
        let mut state = self
            .state
            .try_lock()
            .map_err(|_| anyhow::anyhow!("recognizer busy"))?;
        if let Some(text) = state.matching(id, &audio) {
            return Ok(text.clone());
        }
        let previous = state.draft.take();
        let timeout = Duration::from_secs(3);
        let text = if self.resident() {
            ensure!(
                state.preview_retry.is_none_or(|at| Instant::now() >= at),
                "recognizer recovering"
            );
            // Only the same worker can have the matching prefix. A changed
            // gain, different turn or restart forces a full snapshot.
            let prefix = previous
                .as_ref()
                .filter(|(turn, samples, _)| *turn == id && audio.starts_with(samples))
                .map_or(0, |(_, samples, _)| samples.len());
            let result = self.decode(
                &mut state,
                &audio,
                abort,
                execution_deadline(timeout),
                Some(prefix),
            );
            if result.is_err() {
                state.preview_retry = Some(Instant::now() + timeout);
            }
            result?
        } else {
            transcribe_with_timeout(&self.env, &self.backend, &audio, abort, timeout)?
        };
        ensure!(!abort.load(Ordering::Acquire), "speech input was cancelled");
        state.draft = Some((id, audio, text.clone()));
        Ok(text)
    }

    pub(crate) fn finish(&self, id: u64, audio: &[f32], abort: &Arc<AtomicBool>) -> Result<String> {
        ensure!(!abort.load(Ordering::Acquire), "speech input was cancelled");
        // Only a resident model must serialize decodes. Never make a CLI final
        // wait for a speculative process (or block idle release during a final).
        let resident = self.python.as_deref().filter(|_| fits(audio.len()));
        let slot = if resident.is_some() {
            Some(
                self.state
                    .lock()
                    .map_err(|_| anyhow::anyhow!("recognizer unavailable"))?,
            )
        } else {
            self.state.try_lock().ok()
        };
        if let Some(mut state) = slot {
            ensure!(!abort.load(Ordering::Acquire), "speech input was cancelled");
            let cached = state.matching(id, audio).cloned();
            state.draft = None;
            if let Some(text) = cached {
                return Ok(text);
            }
            if resident.is_some() {
                let timeout = Duration::from_secs(self.env.voice.stt.timeout_secs.clamp(5, 3600));
                let deadline = Instant::now() + timeout;
                // A dead or malformed worker is discarded by decode. Replay
                // once on a fresh offline worker, never reset the time budget.
                let mut decode = || self.decode(&mut state, audio, abort, Some(deadline), None);
                return match decode() {
                    Err(_) if !abort.load(Ordering::Acquire) && Instant::now() < deadline => {
                        decode().context("local recognition failed after worker restart")
                    }
                    other => other,
                };
            }
        }
        transcribe(&self.env, &self.backend, audio, abort)
    }
}

// Only the managed uv environment has a known Python layout. Don't bypass a
// configured wrapper, launch an adjacent PATH interpreter, or fetch weights.
fn managed_python(env: &VoiceEnv, backend: &SttBackend) -> Option<PathBuf> {
    let SttBackend::MlxWhisper { program } = backend else {
        return None;
    };
    let root = crate::setup::deps::install_dir(&env.user_dir, "mlx-whisper");
    let bin = root.join("uv/mlx-whisper/bin");
    let python = bin.join("python");
    (root.is_absolute()
        && env.voice.stt.mlx_whisper_program.to_str() == Some("mlx_whisper")
        && program.canonicalize().ok()? == bin.join("mlx_whisper").canonicalize().ok()?
        && python.is_file()
        && crate::setup::voice::mlx_weights_ready(&env.voice.stt.mlx_whisper_model))
    .then_some(python)
}

fn fits(samples: usize) -> bool {
    // Four bytes per sample, base64 expansion, plus the JSON envelope.
    samples <= (MAX_FRAME - 2048) / 16 * 3
}

fn start(python: &Path, env: &VoiceEnv) -> Result<JsonProcess> {
    let stt = &env.voice.stt;
    let mut cmd = Command::new(python);
    cmd.args([
        "-I",
        "-c",
        include_str!("mlx.py"),
        &stt.mlx_whisper_model,
        language_or_auto(&stt.language),
        local_prompt(&stt.language).unwrap_or_default(),
    ])
    .env("HF_HUB_OFFLINE", "1");
    JsonProcess::start(cmd, Default::default()).map_err(anyhow::Error::msg)
}

impl Stream {
    fn decode(
        &self,
        state: &mut State,
        audio: &[f32],
        abort: &AtomicBool,
        deadline: Option<Instant>,
        preview_prefix: Option<usize>,
    ) -> Result<String> {
        let cancelled = || abort.load(Ordering::Acquire);
        ensure!(!cancelled(), "speech input was cancelled");
        ensure!(fits(audio.len()), "audio snapshot too large");
        let mut prefix = preview_prefix.unwrap_or(0);
        if !state.process.as_mut().is_some_and(JsonProcess::alive) {
            state.process = None;
        }
        let mut worker = match state.process.take() {
            Some(process) => process,
            None => {
                prefix = 0;
                start(
                    self.python.as_deref().context("missing local worker")?,
                    &self.env,
                )?
            }
        };
        let pcm: Vec<_> = audio[prefix..]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let reply = worker
            .request_yieldable(
                json!({"pcm": STANDARD.encode(pcm), "prefix": prefix,
                       "preview": preview_prefix.is_some(), "glossary": self.glossary}),
                deadline,
                || Ok(()),
                cancelled,
                0,
                |_| Err("unexpected recognition callback".into()),
            )
            .map_err(anyhow::Error::msg)?
            .ok_or_else(|| anyhow::anyhow!("speech input was cancelled"))?;
        ensure!(!cancelled(), "speech input was cancelled");
        let text = reply
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("invalid MLX Whisper result"))?;
        state.process = Some(worker);
        state.preview_retry = None;
        Ok(clean_transcript(text))
    }
}

// An explicit profile, not a user-supplied path. The only consumer is
// managed offline MLX over stdin. Do not put these terms in argv or errors.
fn glossary(user_dir: &Path, name: &str) -> Option<String> {
    if !user_dir.is_absolute()
        || !(1..=32).contains(&name.len())
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return None;
    }
    let mut path = user_dir.to_path_buf();
    for component in ["voice", "vocabulary", &format!("{name}.txt")] {
        path.push(component);
        if path.symlink_metadata().ok()?.is_symlink() {
            return None;
        }
    }
    if !path.is_file() {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(1025)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > 1024 {
        return None;
    }
    let terms: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if !(1..=32).contains(&terms.len())
        || terms.iter().any(|s| {
            s.len() > 48
                || !s.as_bytes()[0].is_ascii_alphabetic()
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.+-#".contains(&c))
        })
    {
        return None;
    }
    Some(terms.join(", "))
}

#[cfg(test)]
mod tests;
