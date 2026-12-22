//! TTS backend resolution, safe command construction and audio playback.
pub(crate) mod piper;
pub mod tool;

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

/// Portable eSpeak bundles keep their dictionaries under <prefix>/share.
pub(crate) fn espeak_data_dir(program: &Path) -> Option<PathBuf> {
    let share = program.parent()?.parent()?.join("share");
    share
        .join("espeak-ng-data/phontab")
        .is_file()
        .then_some(share)
}

pub(crate) const PIPER_NEEDS_VOICE: &str = "Piper needs a voice.";
pub(crate) const PIPER_NEEDS_PROGRAM: &str = "Piper is not installed.";
pub(crate) const PIPER_NEEDS_BOTH: &str = "Piper needs a program and voice.";
pub(crate) const PIPER_CUSTOM_PROGRAM_MISSING: &str =
    "Piper’s configured program is unavailable. Restore it or reset the program to Piper.";
pub(crate) const PIPER_CUSTOM_VOICE_MISSING: &str = "Piper’s configured voice is missing or incomplete. Restore its model and matching .onnx.json file, or clear the custom voice path to choose a download.";

// Recognize the old managed path for repair, but never offer or download Lessac.
pub(crate) fn legacy_piper_model(home: &Path) -> PathBuf {
    crate::config::paths::piper_models_dir(home).join("en_US-lessac-medium.onnx")
}

pub(crate) fn piper_model_ready(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
        && std::fs::read(path.with_added_extension("json")).is_ok_and(|bytes| {
            serde_json::from_slice::<serde_json::Value>(&bytes).is_ok_and(|v| {
                v["audio"]["sample_rate"]
                    .as_u64()
                    .is_some_and(|rate| rate > 0)
                    && v["phoneme_id_map"].is_object()
            })
        })
}

pub(crate) fn piper_voice_problem(home: &Path, model: Option<&Path>) -> Option<&'static str> {
    match model {
        Some(path) if piper_model_ready(path) => None,
        Some(path)
            if path != legacy_piper_model(home)
                && !super::piper::PIPER_VOICES
                    .iter()
                    .any(|voice| path == voice.model(home)) =>
        {
            Some(PIPER_CUSTOM_VOICE_MISSING)
        }
        _ => Some(PIPER_NEEDS_VOICE),
    }
}

pub(crate) fn piper_program(env: &VoiceEnv) -> Option<PathBuf> {
    process::voice_program(&env.user_dir, "piper", &env.voice.tts.piper_program)
}

pub(crate) fn piper_setup_problem(env: &VoiceEnv, program_found: bool) -> Option<&'static str> {
    let cfg = &env.voice.tts;
    let model = piper_voice_problem(&env.user_dir, cfg.piper_model.as_deref());
    match (program_found, model) {
        (_, Some(PIPER_CUSTOM_VOICE_MISSING)) => model,
        (true, _) => model,
        (false, _) if cfg.piper_program != Path::new("piper") => Some(PIPER_CUSTOM_PROGRAM_MISSING),
        (false, None) => Some(PIPER_NEEDS_PROGRAM),
        (false, Some(_)) => Some(PIPER_NEEDS_BOTH),
    }
}

pub fn resolve_backend(env: &VoiceEnv) -> Result<TtsBackend> {
    let tts = &env.voice.tts;
    let say = || {
        process::which(&tts.say_program)
            .map(TtsBackend::Say)
            .context("macOS say is unavailable")
    };
    let piper = || {
        let program = piper_program(env);
        if let Some(problem) = piper_setup_problem(env, program.is_some()) {
            bail!(problem);
        }
        Ok(TtsBackend::Piper(program.expect("Piper program ready")))
    };
    let espeak = || {
        process::voice_program(&env.user_dir, "espeak-ng", &tts.espeak_program)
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
            if let Some(data) = espeak_data_dir(program) {
                spec = spec.arg("--path").arg(data);
            }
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
    // Curated voices are single-speaker and do not use a custom speaker ID.
    if !cfg.voice.is_empty()
        && !super::piper::PIPER_VOICES
            .iter()
            .any(|voice| model == &voice.model(&env.user_dir))
    {
        ensure!(super::valid_voice(&cfg.voice), "invalid TTS voice name");
        spec = spec.arg("--speaker").arg(&cfg.voice);
    }
    Ok(spec)
}

pub(crate) mod kokoro;
mod lead_in;
mod streaming;
use streaming::OpenAiStream;
pub(super) use streaming::Piper;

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
        native_wav: bool,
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
    let pronounced = super::speakable::pronunciation(text, limit);
    let text = pronounced.as_str();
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
        TtsBackend::OpenAi if live_piper.is_some() => "speech.wav",
        TtsBackend::OpenAi => "speech.mp3",
        TtsBackend::Piper(_) | TtsBackend::Espeak(_) | TtsBackend::Kokoro(_) => "speech.wav",
    });
    #[cfg(windows)]
    let native_wav = matches!(backend, TtsBackend::Kokoro(_) | TtsBackend::Piper(_));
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
            // Live playback needs a waveform even without the streaming ffplay path.
            let format = if live_piper.is_some() { "wav" } else { "mp3" };
            let mut response = streaming::openai_request(env, text, cancel, format)?;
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
            // Only a warm worker gets one fresh attempt. No audio has reached the
            // player yet, and a failed/cancelled line must never poison the next clip.
            if let Some(mut warm) = worker.take()
                && warm.synthesize(text, &audio, cancel).is_ok()
            {
                *worker = Some(warm);
            }
            if worker.is_none() {
                ensure!(!cancel.load(Ordering::SeqCst), "speech cancelled");
                let mut fresh = Piper::start(&program, env)?;
                fresh.synthesize(text, &audio, cancel)?;
                *worker = Some(fresh);
            }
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
        native_wav,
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
        let (_playing, lead_in) = lead_in::begin(env.voice.tts.lead_in_ms);
        match self.0 {
            AudioSource::Stream(stream) => stream.play(cancel, envelope, lead_in),
            AudioSource::File {
                _temp,
                path,
                #[cfg(windows)]
                native_wav,
            } => {
                // Best effort: a player that cannot play the silence reports its error on the
                // clip itself. Echo matching starts with the clip, not the silence.
                if let Ok(Some(silence)) = lead_in::silent_wav(_temp.path(), lead_in) {
                    let _ = play_file(
                        env,
                        &silence,
                        #[cfg(windows)]
                        true,
                        cancel,
                    );
                }
                if let Some(envelope) = envelope {
                    envelope.start_reference(std::time::Instant::now());
                }
                play_file(
                    env,
                    &path,
                    #[cfg(windows)]
                    native_wav,
                    cancel,
                )
            }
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
    #[cfg(windows)] native_wav: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<()> {
    let configured = &env.voice.tts.player;
    #[cfg(windows)]
    if native_wav && configured.is_empty() {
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
                    .context("Speech playback requires a UTF-8 audio path")?
                    .as_bytes(),
            ),
            cancel,
            Duration::from_secs(300),
        )
        .context("playing synthesized speech")?;
        return Ok(());
    }
    play_with_player(configured, audio, env.voice.tts.volume, cancel, |name| {
        process::which(Path::new(name))
    })
    .context("playing synthesized speech")
}

fn play_with_player(
    configured: &[String],
    audio: &Path,
    volume: u32,
    cancel: &AtomicBool,
    mut resolve: impl FnMut(&str) -> Option<PathBuf>,
) -> Result<()> {
    let timeout = Duration::from_secs(300);
    let mut failed = Vec::new();
    let mut last_error = None;
    loop {
        ensure!(
            !cancel.load(std::sync::atomic::Ordering::SeqCst),
            "speech cancelled"
        );
        let playback = file_player(configured, audio, volume, |name| {
            resolve(name).filter(|program| !failed.contains(program))
        })
        .map_err(|error| last_error.take().unwrap_or(error))?;
        // The runtime returns Err only for a spawn failure. Once started, even
        // a nonzero exit might have played audio, so never replay that clip.
        match crate::runtime::process::run(
            playback.command(),
            None,
            timeout,
            64 * 1024 * 1024,
            cancel,
            &mut |_, _| {},
        ) {
            Ok(output) => {
                ensure!(
                    output.success(),
                    "{}",
                    output.failure(&playback.program.display().to_string(), timeout)
                );
                return Ok(());
            }
            Err(error) if configured.is_empty() => {
                failed.push(playback.program);
                last_error = Some(anyhow::Error::msg(error));
            }
            Err(error) => return Err(anyhow::Error::msg(error)),
        }
    }
}

fn file_player(
    configured: &[String],
    audio: &Path,
    volume: u32,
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
            for arg in volume_args(name, volume) {
                playback = playback.arg(arg);
            }
            return Ok(playback.arg(audio));
        }
    }
    bail!("no audio player installed; configure voice.tts.player")
}

/// The option that plays at `percent` of normal volume, for players that take one. Full
/// volume passes nothing, so the default command line is unchanged.
pub(super) fn volume_args(player: &str, percent: u32) -> Vec<String> {
    let percent = percent.min(100);
    if percent == 100 {
        return Vec::new();
    }
    let scale = f64::from(percent) / 100.0;
    match player {
        "afplay" => vec!["-v".into(), format!("{scale}")],
        // PulseAudio's 100% is 65536.
        "paplay" => vec![format!("--volume={}", (scale * 65536.0).round() as u32)],
        "pw-play" => vec![format!("--volume={scale}")],
        "ffplay" => vec!["-volume".into(), percent.to_string()],
        // aplay has no volume option.
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
