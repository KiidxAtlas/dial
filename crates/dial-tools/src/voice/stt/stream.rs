//! Live recognition only. Capture never waits on the model or this lock.
use super::{SttBackend, VoiceEnv, clean_transcript, language_or_auto, transcribe};
use crate::runtime::json_transport::{JsonProcess, MAX_FRAME, execution_deadline};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{
    path::PathBuf,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub(crate) struct Stream {
    env: VoiceEnv,
    backend: SttBackend,
    mlx: Option<Mutex<Mlx>>,
}

struct Mlx {
    python: PathBuf,
    process: Option<JsonProcess>,
    // At most one draft, consumed only by an identical final in this utterance.
    draft: Option<(u64, Vec<f32>, String)>,
}

impl Stream {
    pub(crate) fn new(env: &VoiceEnv, backend: SttBackend) -> Self {
        let mlx = managed_python(env, &backend).map(|python| {
            Mutex::new(Mlx {
                python,
                process: None,
                draft: None,
            })
        });
        Self {
            env: env.clone(),
            backend,
            mlx,
        }
    }

    pub(crate) fn resident(&self) -> bool {
        self.mlx.is_some()
    }

    pub(crate) fn local(&self) -> bool {
        self.backend != SttBackend::OpenAi
    }

    pub(crate) fn prewarm(&self) {
        if let Some(slot) = &self.mlx
            && let Ok(mut mlx) = slot.lock()
            && mlx.process.is_none()
        {
            mlx.process = mlx.start(&self.env).ok();
        }
    }

    /// Never interrupt a speculative decode. A busy worker can be retired on
    /// the next idle interval instead.
    pub(crate) fn release_idle(&self) {
        if let Some(slot) = &self.mlx
            && let Ok(mut mlx) = slot.try_lock()
        {
            mlx.draft = None;
            mlx.process = None;
        }
    }

    pub(crate) fn preview(
        &self,
        id: u64,
        audio: Vec<f32>,
        abort: &Arc<AtomicBool>,
    ) -> Result<String> {
        ensure!(self.local(), "remote previews are disabled");
        let Some(slot) = &self.mlx else {
            return transcribe(&self.env, &self.backend, &audio, abort);
        };
        // Never queue speculative work behind a final.
        let mut mlx = slot
            .try_lock()
            .map_err(|_| anyhow::anyhow!("recognizer busy"))?;
        let text = mlx.decode(&self.env, &audio, abort, Duration::from_secs(3))?;
        mlx.draft = Some((id, audio, text.clone()));
        Ok(text)
    }

    pub(crate) fn finish(&self, id: u64, audio: &[f32], abort: &Arc<AtomicBool>) -> Result<String> {
        ensure!(!abort.load(Ordering::Acquire), "speech input was cancelled");
        if let Some(slot) = &self.mlx
            && fits(audio.len())
        {
            let mut mlx = slot
                .lock()
                .map_err(|_| anyhow::anyhow!("recognizer unavailable"))?;
            ensure!(!abort.load(Ordering::Acquire), "speech input was cancelled");
            if let Some((turn, samples, text)) = mlx.draft.take()
                && turn == id
                && samples == audio
                && !text.is_empty()
            {
                return Ok(text);
            }
            let timeout = Duration::from_secs(self.env.voice.stt.timeout_secs.clamp(5, 3600));
            return mlx.decode(&self.env, audio, abort, timeout);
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
    samples <= (MAX_FRAME - 128) / 16 * 3
}

impl Mlx {
    fn start(&self, env: &VoiceEnv) -> Result<JsonProcess> {
        let stt = &env.voice.stt;
        let mut cmd = Command::new(&self.python);
        cmd.args([
            "-I",
            "-c",
            include_str!("mlx.py"),
            &stt.mlx_whisper_model,
            language_or_auto(&stt.language),
        ])
        .env("HF_HUB_OFFLINE", "1");
        JsonProcess::start(cmd, Default::default()).map_err(anyhow::Error::msg)
    }

    fn decode(
        &mut self,
        env: &VoiceEnv,
        audio: &[f32],
        abort: &AtomicBool,
        timeout: Duration,
    ) -> Result<String> {
        self.draft = None;
        let cancelled = || abort.load(Ordering::Acquire);
        ensure!(!cancelled(), "speech input was cancelled");
        ensure!(fits(audio.len()), "audio snapshot too large");
        if !self.process.as_mut().is_some_and(JsonProcess::alive) {
            self.process = Some(self.start(env)?);
        }
        let mut worker = self.process.take().expect("recognizer started above");
        let pcm: Vec<_> = audio.iter().flat_map(|v| v.to_le_bytes()).collect();
        let reply = worker
            .request_yieldable(
                json!({"pcm": STANDARD.encode(pcm)}),
                execution_deadline(timeout),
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
        self.process = Some(worker);
        Ok(clean_transcript(text))
    }
}

#[cfg(test)]
mod tests;
