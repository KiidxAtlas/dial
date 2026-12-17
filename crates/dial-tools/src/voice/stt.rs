//! Speech-to-text backends: local whisper.cpp, local mlx-whisper, or the OpenAI transcription API.

use crate::config::voice::SttBackendChoice;
use crate::voice::process::{self, CommandSpec};
use crate::voice::{VoiceEnv, wav};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

mod stream;
pub(super) use stream::Stream;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SttBackend {
    WhisperCpp { program: PathBuf, model: PathBuf },
    MlxWhisper { program: PathBuf },
    OpenAi,
}

/// Pick the configured backend, or in `auto` the first available local one, then OpenAI.
pub fn resolve_backend(env: &VoiceEnv) -> Result<SttBackend> {
    resolve(env, true)
}

/// Resolve a local recognizer without consulting remote credentials or falling back to an API.
pub(crate) fn resolve_local_backend(env: &VoiceEnv) -> Result<SttBackend> {
    resolve(env, false)
}

fn resolve(env: &VoiceEnv, allow_remote: bool) -> Result<SttBackend> {
    let stt = &env.voice.stt;
    let whisper_cpp = || -> Result<SttBackend> {
        let model = stt
            .whisper_cpp_model
            .clone()
            .context("whisper.cpp needs voice.stt.whisper_cpp_model (a ggml model file)")?;
        ensure!(
            model.is_file(),
            "whisper.cpp model {} does not exist",
            model.display()
        );
        let program =
            process::voice_program(&env.user_dir, "whisper-cpp", &stt.whisper_cpp_program)
                .with_context(|| {
                    format!(
                        "{} is not installed (whisper.cpp)",
                        stt.whisper_cpp_program.display()
                    )
                })?;
        Ok(SttBackend::WhisperCpp { program, model })
    };
    let mlx = || -> Result<SttBackend> {
        let program =
            process::voice_program(&env.user_dir, "mlx-whisper", &stt.mlx_whisper_program)
                .with_context(|| {
                    format!(
                        "{} is not installed (pip install mlx-whisper)",
                        stt.mlx_whisper_program.display()
                    )
                })?;
        Ok(SttBackend::MlxWhisper { program })
    };
    match stt.backend {
        SttBackendChoice::WhisperCpp => whisper_cpp(),
        SttBackendChoice::MlxWhisper => mlx(),
        SttBackendChoice::Openai if !allow_remote => {
            bail!("wake-word standby requires local whisper.cpp or MLX Whisper recognition")
        }
        SttBackendChoice::Openai => {
            env.openai_key()?;
            Ok(SttBackend::OpenAi)
        }
        SttBackendChoice::Auto => {
            if let Ok(backend) = whisper_cpp() {
                return Ok(backend);
            }
            if cfg!(all(target_os = "macos", target_arch = "aarch64"))
                && let Ok(backend) = mlx()
            {
                return Ok(backend);
            }
            if allow_remote && env.openai_available() {
                return Ok(SttBackend::OpenAi);
            }
            if !allow_remote {
                bail!("wake-word standby requires local whisper.cpp or MLX Whisper recognition");
            }
            bail!(
                "no speech-to-text backend: set voice.stt.whisper_cpp_model for whisper.cpp, install mlx-whisper (Apple Silicon), or provide an OpenAI API key"
            )
        }
    }
}

/// `whisper-cli -m MODEL -f WAV -l LANG -nt -np`: transcript only, on stdout.
pub fn whisper_cpp_command(
    program: &Path,
    model: &Path,
    audio: &Path,
    language: &str,
) -> CommandSpec {
    CommandSpec::new(program)
        .arg("-m")
        .arg(model)
        .arg("-f")
        .arg(audio)
        .arg("-l")
        .arg(language_or_auto(language))
        .arg("-nt")
        .arg("-np")
}

/// `mlx_whisper WAV --model M --output-format txt --output-dir DIR --output-name NAME --verbose False`.
pub fn mlx_whisper_command(
    program: &Path,
    model: &str,
    audio: &Path,
    language: &str,
    out_dir: &Path,
    out_name: &str,
) -> CommandSpec {
    let mut spec = CommandSpec::new(program)
        .arg(audio)
        .arg("--model")
        .arg(model)
        .arg("--output-format")
        .arg("txt")
        .arg("--output-dir")
        .arg(out_dir)
        .arg("--output-name")
        .arg(out_name)
        .arg("--verbose")
        .arg("False");
    let language = language_or_auto(language);
    if language != "auto" {
        spec = spec.arg("--language").arg(language);
    }
    spec
}

/// A BCP-47-like language code, or `auto`. A leading `-` is rejected so a configured value can never
/// be parsed as a flag by the external transcriber.
fn language_or_auto(language: &str) -> &str {
    let trimmed = language.trim();
    if trimmed.is_empty()
        || trimmed.len() > 12
        || !trimmed.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        "auto"
    } else {
        trimmed
    }
}

/// A `multipart/form-data` body with text `fields` and one WAV file part.
pub fn multipart_body(
    boundary: &str,
    fields: &[(&str, &str)],
    file_name: &str,
    file: &[u8],
) -> Vec<u8> {
    let mut body = Vec::with_capacity(file.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(file);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

// Never derive a prompt from workspace contents, history, or an environment
// value. Local CLI arguments may be visible to other processes.
const DEVELOPER_HINTS: &str = "GitHub, Git, Rust, Cargo, Python, TypeScript, JavaScript, JSON, YAML, TOML, SQL, API, CLI, HTTP, WebSocket, Docker, Kubernetes.";

fn developer_hints(language: &str, enabled: Option<&str>) -> Option<&'static str> {
    (enabled == Some("1")
        && language_or_auto(language)
            .split(['-', '_'])
            .next()?
            .eq_ignore_ascii_case("en"))
    .then_some(DEVELOPER_HINTS)
}

fn local_prompt(language: &str) -> Option<&'static str> {
    developer_hints(
        language,
        std::env::var("DIAL_VOICE_DEVELOPER_HINTS").ok().as_deref(),
    )
}

// Keep custom program contracts unchanged, even when hints are enabled.
fn with_prompt(spec: CommandSpec, configured: &Path, prompt: Option<&str>) -> CommandSpec {
    match (configured.to_str(), prompt) {
        (Some("whisper-cli"), Some(text)) => spec.arg("--prompt").arg(text),
        (Some("mlx_whisper"), Some(text)) => spec.arg("--initial-prompt").arg(text),
        _ => spec,
    }
}

/// Transcribe 16 kHz mono samples. Returns trimmed text (possibly empty for non-speech).
pub fn transcribe(
    env: &VoiceEnv,
    backend: &SttBackend,
    samples: &[f32],
    cancel: &Arc<AtomicBool>,
) -> Result<String> {
    transcribe_with_timeout(
        env,
        backend,
        samples,
        cancel,
        Duration::from_secs(env.voice.stt.timeout_secs.clamp(5, 3600)),
    )
}

fn transcribe_with_timeout(
    env: &VoiceEnv,
    backend: &SttBackend,
    samples: &[f32],
    cancel: &Arc<AtomicBool>,
    timeout: Duration,
) -> Result<String> {
    let stt = &env.voice.stt;
    let wav_bytes = wav::encode_pcm16(samples, wav::SAMPLE_RATE);
    let text = match backend {
        SttBackend::WhisperCpp { program, model } => {
            let dir = tempfile::tempdir().context("creating a scratch directory for audio")?;
            let audio = dir.path().join("utterance.wav");
            std::fs::write(&audio, &wav_bytes)?;
            let spec = whisper_cpp_command(program, model, &audio, &stt.language);
            let spec = with_prompt(spec, &stt.whisper_cpp_program, local_prompt(&stt.language));
            let done = process::run(&spec, None, cancel, timeout)?;
            let text = String::from_utf8_lossy(&done.stdout).into_owned();
            if text.trim().is_empty() && !done.stderr.is_empty() {
                bail!("whisper.cpp produced no transcript: {}", done.stderr);
            }
            text
        }
        SttBackend::MlxWhisper { program } => {
            let dir = tempfile::tempdir().context("creating a scratch directory for audio")?;
            let audio = dir.path().join("utterance.wav");
            std::fs::write(&audio, &wav_bytes)?;
            let spec = mlx_whisper_command(
                program,
                &stt.mlx_whisper_model,
                &audio,
                &stt.language,
                dir.path(),
                "transcript",
            );
            let spec = with_prompt(spec, &stt.mlx_whisper_program, local_prompt(&stt.language));
            process::run(&spec, None, cancel, timeout)?;
            std::fs::read_to_string(dir.path().join("transcript.txt"))
                .context("mlx_whisper did not write a transcript")?
        }
        SttBackend::OpenAi => openai_transcribe(env, &wav_bytes, cancel.clone(), timeout)?,
    };
    Ok(clean_transcript(&text))
}

fn openai_transcribe(
    env: &VoiceEnv,
    wav_bytes: &[u8],
    cancel: Arc<AtomicBool>,
    timeout: Duration,
) -> Result<String> {
    let key = env.openai_key()?;
    let stt = &env.voice.stt;
    let boundary = format!("dial-voice-{:016x}", rand::random::<u64>());
    let language = language_or_auto(&stt.language);
    let mut fields = vec![
        ("model", stt.openai_model.as_str()),
        ("response_format", "json"),
    ];
    if language != "auto" {
        fields.push(("language", language));
    }
    let body = multipart_body(&boundary, &fields, "utterance.wav", wav_bytes);
    let agent = crate::llm::agent_with(timeout.as_secs(), true, Some(cancel), None);
    let mut response = agent
        .post(&env.openai_url("audio/transcriptions"))
        .header("Authorization", format!("Bearer {key}"))
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body[..])
        .map_err(|e| anyhow::anyhow!("transcription request failed: {e}"))?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(4 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .context("reading the transcription response")?;
    if !(200..300).contains(&status) {
        bail!(
            "transcription failed (HTTP {status}): {}",
            api_error(&bytes)
        );
    }
    let value: Value =
        serde_json::from_slice(&bytes).context("transcription response is not JSON")?;
    Ok(value["text"].as_str().unwrap_or_default().to_owned())
}

/// The `error.message` of an OpenAI-style error body, or a short excerpt.
pub(crate) fn api_error(bytes: &[u8]) -> String {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| {
            String::from_utf8_lossy(&bytes[..bytes.len().min(300)])
                .trim()
                .to_owned()
        })
}

/// Collapse whitespace and drop the bracketed non-speech markers Whisper emits for silence.
pub fn clean_transcript(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    let trimmed = out.trim();
    let marker = |s: &str| {
        (s.starts_with('[') && s.ends_with(']')) || (s.starts_with('(') && s.ends_with(')'))
    };
    if marker(trimmed) && !trimmed[1..trimmed.len() - 1].contains(['[', '(']) {
        return String::new();
    }
    trimmed.to_owned()
}

/// A backend-reported speech interval, relative to the supplied clip, not word alignment.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct TranscriptSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    /// No supported backend here performs speaker diarization.
    pub speaker: Option<String>,
}

/// Transcribe an existing WAV with real whisper.cpp JSON offsets. Other backends explicitly fail
/// rather than synthesizing timestamps from the plain-text dictation API.
pub fn transcribe_timeline(
    env: &VoiceEnv,
    backend: &SttBackend,
    audio: &Path,
    duration_ms: u64,
    cancel: &AtomicBool,
) -> Result<Vec<TranscriptSegment>> {
    let SttBackend::WhisperCpp { program, model } = backend else {
        bail!(
            "timestamped transcription currently requires whisper.cpp; selected backend has no implemented timeline adapter (plain dictation remains supported)"
        );
    };
    let dir = tempfile::tempdir()?;
    let prefix = dir.path().join("timeline");
    let spec = CommandSpec::new(program)
        .arg("-m")
        .arg(model)
        .arg("-f")
        .arg(audio)
        .arg("-l")
        .arg(language_or_auto(&env.voice.stt.language))
        .arg("-oj")
        .arg("-of")
        .arg(&prefix)
        .arg("-np");
    process::run(
        &spec,
        None,
        cancel,
        Duration::from_secs(env.voice.stt.timeout_secs.clamp(5, 3600)),
    )?;
    let bytes = read_timeline(&prefix.with_extension("json"))?;
    parse_timeline(&bytes, duration_ms)
}

fn read_timeline(path: &Path) -> Result<Vec<u8>> {
    const MAX_TIMELINE: u64 = 4 * 1024 * 1024;
    let file = std::fs::File::open(path).context("whisper.cpp did not write timeline JSON")?;
    ensure!(
        file.metadata()?.is_file() && file.metadata()?.len() <= MAX_TIMELINE,
        "transcript JSON must be a regular file no larger than 4 MiB"
    );
    let mut bytes = Vec::new();
    file.take(MAX_TIMELINE + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_TIMELINE,
        "transcript JSON exceeds 4 MiB"
    );
    Ok(bytes)
}

fn parse_timeline(bytes: &[u8], duration_ms: u64) -> Result<Vec<TranscriptSegment>> {
    let value: Value = serde_json::from_slice(bytes)?;
    let entries = value["transcription"]
        .as_array()
        .context("missing whisper.cpp transcription array")?;
    ensure!(
        entries.len() <= 2000,
        "too many transcript segments; refine a shorter interval"
    );
    entries
        .iter()
        .map(|entry| {
            let start_ms = entry["offsets"]["from"]
                .as_u64()
                .context("missing segment start offset")?;
            let end_ms = entry["offsets"]["to"]
                .as_u64()
                .context("missing segment end offset")?;
            ensure!(
                start_ms <= end_ms && end_ms <= duration_ms,
                "backend timestamp outside requested clip"
            );
            let text = entry["text"]
                .as_str()
                .context("missing segment text")?
                .trim()
                .to_owned();
            ensure!(text.len() <= 8192, "segment text exceeds 8 KiB");
            Ok(TranscriptSegment {
                start_ms,
                end_ms,
                text,
                speaker: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
