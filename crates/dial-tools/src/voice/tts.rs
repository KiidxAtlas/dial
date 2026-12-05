//! TTS backend resolution, safe command construction and audio playback.
use super::barge_in::PlaybackEnvelope;
use crate::config::voice::TtsBackendChoice;
use crate::voice::VoiceEnv;
use crate::voice::process::{self, CommandSpec};
use anyhow::{Context, Result, bail, ensure};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TtsBackend {
    Say(PathBuf),
    Piper(PathBuf),
    Kokoro(PathBuf),
    Espeak(PathBuf),
    OpenAi,
}

pub fn resolve_backend(env: &VoiceEnv) -> Result<TtsBackend> {
    let tts = &env.voice.tts;
    let say = || {
        process::which(&tts.say_program)
            .map(TtsBackend::Say)
            .context("macOS say is unavailable")
    };
    let piper = || {
        ensure!(
            tts.piper_model.as_ref().is_some_and(|p| p.is_file()),
            "Piper needs voice.tts.piper_model pointing to an ONNX model"
        );
        process::which(&tts.piper_program)
            .map(TtsBackend::Piper)
            .context("Piper is not installed")
    };
    let espeak = || {
        process::which(&tts.espeak_program)
            .map(TtsBackend::Espeak)
            .context("espeak-ng is not installed")
    };
    match tts.backend {
        TtsBackendChoice::Say => say(),
        TtsBackendChoice::Piper => piper(),
        TtsBackendChoice::Kokoro => kokoro::installed(&env.user_dir)
            .map(TtsBackend::Kokoro)
            .context("Kokoro is not set up. Open Settings → Health & setup to download it"),
        TtsBackendChoice::Espeak => espeak(),
        TtsBackendChoice::Openai => {
            env.openai_key()
                .context("OpenAI read-aloud needs audio credentials")?;
            Ok(TtsBackend::OpenAi)
        }
        TtsBackendChoice::Auto => {
            if cfg!(target_os = "macos")
                && let Ok(v) = say()
            {
                return Ok(v);
            }
            if let Ok(v) = piper() {
                return Ok(v);
            }
            if let Ok(v) = espeak() {
                return Ok(v);
            }
            if env.openai_available() {
                return Ok(TtsBackend::OpenAi);
            }
            bail!(
                "no TTS backend available: install say, Piper or espeak-ng, or configure an OpenAI audio key"
            )
        }
    }
}

pub fn command(backend: &TtsBackend, env: &VoiceEnv, output: &Path) -> Result<CommandSpec> {
    let cfg = &env.voice.tts;
    let voice = if !cfg.voice.is_empty() {
        &cfg.voice
    } else {
        &cfg.openai_voice
    };
    if !voice.is_empty() {
        ensure!(super::valid_voice(voice), "invalid TTS voice name");
    }
    Ok(match backend {
        TtsBackend::Say(program) => {
            let mut spec = CommandSpec::new(program)
                .arg("-f")
                .arg("-")
                .arg("-o")
                .arg(output);
            if !cfg.voice.is_empty() {
                spec = spec.arg("-v").arg(&cfg.voice);
            }
            spec.arg("-r")
                .arg((super::clamp_speed(cfg.speed) * 200.0).round().to_string())
        }
        TtsBackend::Piper(program) => piper_command(program, env)?
            .arg("--output_file")
            .arg(output),
        TtsBackend::Espeak(program) => {
            let mut spec = CommandSpec::new(program)
                .arg("--stdin")
                .arg("-w")
                .arg(output)
                .arg("-s")
                .arg((super::clamp_speed(cfg.speed) * 175.0).round().to_string());
            if !cfg.voice.is_empty() {
                spec = spec.arg("-v").arg(&cfg.voice);
            }
            spec
        }
        TtsBackend::Kokoro(_) => bail!("Kokoro uses a local library, not a process command"),
        TtsBackend::OpenAi => bail!("OpenAI TTS is an HTTP backend, not a process command"),
    })
}

fn piper_command(program: &Path, env: &VoiceEnv) -> Result<CommandSpec> {
    let cfg = &env.voice.tts;
    let model = cfg.piper_model.as_ref().context("Piper requires a model")?;
    let mut spec = CommandSpec::new(program).arg("--model").arg(model);
    if !cfg.voice.is_empty() {
        ensure!(super::valid_voice(&cfg.voice), "invalid TTS voice name");
        spec = spec.arg("--speaker").arg(&cfg.voice);
    }
    Ok(spec)
}

pub(crate) mod kokoro;
mod streaming;
use streaming::OpenAiStream;
pub(super) use streaming::Piper;

/// Find one early sentence of plain prose. Hold ambiguous punctuation until a delimiter
/// arrives and defer markup to the settled reply, which supplies the rest as one clip.
pub struct FirstSentence {
    pending: String,
    prefix: String,
    remaining: usize,
    deferred: bool,
}

impl FirstSentence {
    pub fn new(limit: usize) -> Self {
        Self {
            pending: String::new(),
            prefix: String::new(),
            remaining: limit,
            deferred: false,
        }
    }

    pub fn push(&mut self, delta: &str) -> Option<String> {
        if self.deferred || !self.prefix.is_empty() || self.remaining == 0 {
            return None;
        }
        let room = self.remaining.saturating_sub(self.pending.chars().count());
        self.pending.extend(delta.chars().take(room));
        let candidate = self
            .pending
            .split(['`', '~', '['])
            .next()
            .unwrap_or_default();
        let Some(end) = first_sentence_end(candidate) else {
            self.deferred = candidate.len() != self.pending.len()
                || self.pending.chars().count() == self.remaining;
            return None;
        };
        self.prefix = self.pending[..end].to_owned();
        self.pending.clear();
        self.remaining -= self.prefix.chars().count();
        Some(self.prefix.clone())
    }

    /// Only speak a tail from the same accepted reply (not a retracted/retried prefix).
    pub fn tail<'a>(&self, final_text: &'a str) -> Option<(&'a str, usize)> {
        final_text
            .strip_prefix(&self.prefix)
            .map(|tail| (tail, self.remaining))
    }
}

/// Split already sanitized, character-limited text into the first sentence and one tail.
pub fn split_clips(text: &str) -> (&str, Option<&str>) {
    match first_sentence_end(text) {
        Some(end) => (
            &text[..end],
            Some(text[end..].trim_start()).filter(|tail| !tail.is_empty()),
        ),
        None => (text, None),
    }
}

fn first_sentence_end(text: &str) -> Option<usize> {
    text.char_indices().find_map(|(at, mark)| {
        let end = at + mark.len_utf8();
        if !matches!(mark, '.' | '?' | '!' | '。' | '？' | '！')
            || !text[end..].starts_with(char::is_whitespace)
        {
            return None;
        }
        let word = text[..at]
            .split_whitespace()
            .next_back()
            .unwrap_or_default();
        let abbreviation = mark == '.'
            && (word.chars().count() == 1
                || matches!(word, "Mr" | "Mrs" | "Ms" | "Dr" | "vs" | "e.g" | "i.e"));
        (!abbreviation).then_some(end)
    })
}

pub fn speak(env: &VoiceEnv, text: &str, cancel: &Arc<AtomicBool>) -> Result<()> {
    match speak_inner(env, text, cancel) {
        // A user-requested stop kills the child on purpose; it is not a failure.
        Err(_) if cancel.load(std::sync::atomic::Ordering::SeqCst) => Ok(()),
        result => result,
    }
}

fn speak_inner(env: &VoiceEnv, text: &str, cancel: &Arc<AtomicBool>) -> Result<()> {
    synthesize(env, text, cancel, None)?.play(env, cancel)
}

pub struct Audio(AudioSource);

enum AudioSource {
    File {
        _temp: tempfile::TempDir,
        path: PathBuf,
        #[cfg(windows)]
        kokoro_wav: bool,
    },
    Stream(Box<OpenAiStream>),
}

pub(super) fn synthesize(
    env: &VoiceEnv,
    text: &str,
    cancel: &Arc<AtomicBool>,
    live_piper: Option<&std::sync::Mutex<Option<Piper>>>,
) -> Result<Audio> {
    use std::sync::atomic::Ordering;
    ensure!(!cancel.load(Ordering::SeqCst), "speech cancelled");
    let text = text.trim();
    ensure!(!text.is_empty(), "nothing to speak");
    let limit = env.voice.tts.auto_speak_max_chars.max(1);
    let text = match text.char_indices().nth(limit) {
        Some((end, _)) => &text[..end],
        None => text,
    };
    let backend = resolve_backend(env)?;
    if matches!(backend, TtsBackend::OpenAi)
        && live_piper.is_some()
        && let Some(stream) = OpenAiStream::start(env, text, cancel)?
    {
        return Ok(Audio(AudioSource::Stream(Box::new(stream))));
    }
    let temp = tempfile::Builder::new().prefix("dial-tts-").tempdir()?;
    // `say -o` infers the container from the file extension, so each backend writes its real format.
    let audio = temp.path().join(match backend {
        TtsBackend::Say(_) => "speech.aiff",
        TtsBackend::OpenAi => "speech.mp3",
        TtsBackend::Piper(_) | TtsBackend::Espeak(_) | TtsBackend::Kokoro(_) => "speech.wav",
    });
    #[cfg(windows)]
    let kokoro_wav = matches!(backend, TtsBackend::Kokoro(_));
    match (backend, live_piper) {
        (TtsBackend::Kokoro(root), _) => {
            // Existing voice names belong to other backends. Kokoro uses its bundled default.
            kokoro::synthesize(
                &root,
                text,
                super::clamp_speed(env.voice.tts.speed),
                &audio,
                cancel,
            )?;
        }
        (TtsBackend::OpenAi, _) => {
            let mut response = streaming::openai_request(env, text, cancel, "mp3")?;
            let bytes = response
                .body_mut()
                .read_to_vec()
                .context("reading TTS audio")?;
            std::fs::write(&audio, bytes)?;
        }
        (TtsBackend::Piper(program), Some(worker)) => {
            let mut worker = worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            ensure!(!cancel.load(Ordering::SeqCst), "speech cancelled");
            if worker.is_none() {
                *worker = Some(Piper::start(&program, env)?);
            }
            let result = worker
                .as_mut()
                .expect("started Piper")
                .synthesize(text, &audio, cancel);
            if result.is_err() {
                // The protocol has no per-line abort: a cancelled worker must not be reused.
                worker.take();
            }
            result?;
        }
        (local, _) => {
            let spec = command(&local, env, &audio)?;
            process::run(
                &spec,
                Some(text.as_bytes()),
                cancel,
                Duration::from_secs(180),
            )
            .context("synthesizing speech")?;
        }
    }
    ensure!(!cancel.load(Ordering::SeqCst), "speech cancelled");
    Ok(Audio(AudioSource::File {
        _temp: temp,
        path: audio,
        #[cfg(windows)]
        kokoro_wav,
    }))
}

impl Audio {
    pub(super) fn play(self, env: &VoiceEnv, cancel: &Arc<AtomicBool>) -> Result<()> {
        self.play_with_envelope(env, cancel, None)
    }

    pub(super) fn play_with_envelope(
        self,
        env: &VoiceEnv,
        cancel: &Arc<AtomicBool>,
        envelope: Option<&PlaybackEnvelope>,
    ) -> Result<()> {
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        match self.0 {
            AudioSource::Stream(stream) => stream.play(cancel, envelope),
            AudioSource::File {
                _temp,
                path,
                #[cfg(windows)]
                kokoro_wav,
            } => play_file(
                env,
                &path,
                #[cfg(windows)]
                kokoro_wav,
                cancel,
            ),
        }
    }

    pub fn seed_playback_envelope(&self, envelope: &PlaybackEnvelope) {
        if let AudioSource::File { path, .. } = &self.0 {
            super::barge_in::file_envelope(path, envelope);
        }
    }
}

fn play_file(
    env: &VoiceEnv,
    audio: &Path,
    #[cfg(windows)] kokoro_wav: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<()> {
    let configured = &env.voice.tts.player;
    #[cfg(windows)]
    if kokoro_wav && configured.is_empty() {
        // Windows ships a WAV player in .NET; keep playback cancellable through the same
        // worker and pass the path as data rather than interpolating PowerShell source.
        let playback = CommandSpec::new("powershell.exe")
            .arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-Command")
            .arg("$ErrorActionPreference = 'Stop'; $inputReader = [IO.StreamReader]::new([Console]::OpenStandardInput(), [Text.Encoding]::UTF8); $player = [System.Media.SoundPlayer]::new($inputReader.ReadToEnd()); $player.PlaySync()");
        process::run(
            &playback,
            Some(
                audio
                    .to_str()
                    .context("Kokoro requires a UTF-8 audio path")?
                    .as_bytes(),
            ),
            cancel,
            Duration::from_secs(300),
        )
        .context("playing synthesized speech")?;
        return Ok(());
    }
    let playback = file_player(configured, audio, |name| process::which(Path::new(name)))?;
    process::run(&playback, None, cancel, Duration::from_secs(300))
        .context("playing synthesized speech")?;
    Ok(())
}

fn file_player(
    configured: &[String],
    audio: &Path,
    mut resolve: impl FnMut(&str) -> Option<PathBuf>,
) -> Result<CommandSpec> {
    if let Some((program, args)) = configured.split_first() {
        let mut playback = CommandSpec::new(program);
        if Path::new(program).file_name().is_some_and(|name| {
            name.eq_ignore_ascii_case("ffplay") || name.eq_ignore_ascii_case("ffplay.exe")
        }) {
            // Like the auto-detected player, release the playback lane at EOF.
            // Keep explicit user options last so they can override this default.
            playback = playback.arg("-autoexit");
        }
        for arg in args {
            playback = playback.arg(arg);
        }
        return Ok(playback.arg(audio));
    }
    for name in ["afplay", "paplay", "aplay", "pw-play", "ffplay"] {
        if let Some(program) = resolve(name) {
            let mut playback = CommandSpec::new(program);
            if name == "ffplay" {
                // The playback lane cannot advance until the player exits, even at EOF.
                playback = playback.arg("-nodisp").arg("-autoexit");
            }
            return Ok(playback.arg(audio));
        }
    }
    bail!("no audio player installed; configure voice.tts.player")
}

#[cfg(test)]
mod tests;
