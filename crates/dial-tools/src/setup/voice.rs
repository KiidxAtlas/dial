//! Preparation for an explicitly confirmed voice backend selection. Returns runtime/model
//! settings for the caller to commit atomically with its selector; never writes settings.
use super::deps::{self, plan::Step, run};
use crate::config::voice::{SttBackendChoice, TtsBackendChoice};
use crate::config::{paths::Layout, settings_store::Change, types::Config};
use crate::voice::{VoiceEnv, process, stt, tts};
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use tts::piper_model_ready;

use crate::voice::piper::{PIPER_VOICES, PiperVoice};

type Install = fn(&str, &deps::Env, &AtomicBool, &mut dyn FnMut(&str)) -> Result<PathBuf>;
type Download = fn(&PiperVoice, &Path, &AtomicBool, &mut dyn FnMut(&str)) -> Result<()>;

struct PiperSetup {
    blocker: fn(&deps::Recipe, &deps::Env) -> Option<String>,
    locate: fn(&VoiceEnv) -> Option<PathBuf>,
    install: Install,
    download: Download,
}

const PIPER_SETUP: PiperSetup = PiperSetup {
    blocker: deps::plan::setup_blocker,
    locate: tts::piper_program,
    install: run::install_with_requirements,
    download: download_piper_voice,
};

/// In-context Desktop setup. A check never installs or writes; applying a choice requires a click.
pub fn desktop_setup(
    layout: &Layout,
    kind: &str,
    choice: Option<&str>,
    progress: &mut dyn FnMut(&str),
) -> Result<serde_json::Value> {
    desktop_setup_with(layout, kind, choice, progress, &PIPER_SETUP)
}

fn desktop_setup_with(
    layout: &Layout,
    kind: &str,
    choice: Option<&str>,
    progress: &mut dyn FnMut(&str),
    piper_setup: &PiperSetup,
) -> Result<serde_json::Value> {
    use crate::config::settings_store::{self, Scope};
    use serde_json::json;
    let overlay = toml::Table::new();
    let config = settings_store::load_config(layout, &overlay)?;
    // Wake setup must never enable remote dictation just because an API key exists.
    let wake = kind == "wake";
    let kind = if wake { "microphone" } else { kind };
    let (section, path, choices): (_, _, &[(&str, &str)]) = match kind {
        "microphone"
            if config.voice.stt.backend == SttBackendChoice::MlxWhisper
                || (config.voice.stt.backend == SttBackendChoice::Auto
                    && matches!(
                        stt::resolve_local_backend(&VoiceEnv::from_config(&config)),
                        Ok(stt::SttBackend::MlxWhisper { .. })
                    )) =>
        {
            (
                "stt",
                "voice.stt.backend",
                &[("mlx-whisper", "MLX Whisper")],
            )
        }
        "microphone" if config.voice.stt.backend == SttBackendChoice::Openai => {
            ("stt", "voice.stt.backend", &[])
        }
        "microphone" => (
            "stt",
            "voice.stt.backend",
            &[("whisper-cpp", "Whisper.cpp")],
        ),
        "speaker" if config.voice.tts.backend == TtsBackendChoice::Espeak => {
            ("tts", "voice.tts.backend", &[("espeak", "eSpeak NG")])
        }
        "speaker"
            if !matches!(
                config.voice.tts.backend,
                TtsBackendChoice::Auto | TtsBackendChoice::Kokoro
            ) =>
        {
            ("tts", "voice.tts.backend", &[])
        }
        "speaker" => (
            "tts",
            "voice.tts.backend",
            &[("kokoro", "Kokoro (English)")],
        ),
        _ => anyhow::bail!("Unknown voice setup target"),
    };
    let current = if kind == "microphone" {
        serde_json::to_value(config.voice.stt.backend)?
    } else {
        serde_json::to_value(config.voice.tts.backend)?
    };
    let current = current.as_str().context("Invalid voice backend")?;
    let mic = kind == "microphone";
    let check = |config: &Config, backend: &str| {
        if wake {
            stt::resolve_local_backend(&VoiceEnv::from_config(config))?;
        }
        ready(config, path, backend)
    };
    let readiness = check(&config, current);
    let working = readiness.is_ok();
    let enable_only = mic && working && !config.voice.stt.enabled;
    let enable = || Change::Set {
        path: "voice.stt.enabled".into(),
        value: true.into(),
    };
    let project = settings_store::load_layer(layout, Scope::Project)?;
    let scope = if project.get("voice").and_then(|v| v.get(section)).is_some() {
        Scope::Project
    } else {
        Scope::Global
    };
    let piper = candidate(&config, "piper");
    let piper_program_found = (piper_setup.locate)(&piper).is_some();
    let piper_problem = tts::piper_setup_problem(&piper, piper_program_found);
    let piper_blocker = || match piper_problem {
        Some(problem @ (tts::PIPER_CUSTOM_VOICE_MISSING | tts::PIPER_CUSTOM_PROGRAM_MISSING)) => {
            Some(problem.to_owned())
        }
        _ if piper_program_found => None,
        _ => (piper_setup.blocker)(
            deps::recipe("piper").expect("registered Piper"),
            &deps::Env::for_layout(layout),
        ),
    };
    let piper_options = || {
        if piper_blocker().is_some() {
            return vec![];
        }
        let mut options = Vec::new();
        if !piper_program_found
            && piper
                .voice
                .tts
                .piper_model
                .as_deref()
                .is_some_and(piper_model_ready)
        {
            options.push(json!({"id":"piper", "label":"Set up Piper"}));
        }
        options.extend(PIPER_VOICES.iter().map(|voice| {
            let model = voice.model(&layout.user_dir);
            let installed = piper_model_ready(&model);
            let selected = installed
                && current == "piper"
                && config.voice.tts.piper_model.as_ref() == Some(&model);
            json!({"id": voice.id, "label": voice.label, "installed": installed, "selected": selected})
        }));
        options
    };
    let available = |backend| {
        let id = recipe_for(path, backend).expect("known voice choice");
        let recipe = deps::recipe(id).expect("registered voice recipe");
        let env = deps::Env::for_layout(layout);
        if id == "mlx-whisper" && !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            return false;
        }
        if id == "mlx-whisper" && process::which(&config.voice.stt.mlx_whisper_program).is_some() {
            // Preparing the model with the installed runtime doesn't require uv.
            return true;
        }
        ready(&config, path, backend).is_ok() || (piper_setup.blocker)(recipe, &env).is_none()
    };
    // Recheck on apply: a repaired or newly selected backend must not be replaced.
    let blocked_kokoro = !mic && current == "kokoro" && !working && !available("kokoro");
    if let Some(choice) = choice {
        let voice = (!mic)
            .then(|| PIPER_VOICES.iter().find(|voice| voice.id == choice))
            .flatten();
        let piper_choice = !mic && (voice.is_some() || choice == "piper");
        let backend_choice = if piper_choice { "piper" } else { choice };
        ensure!(
            choice == "enable"
                || current == "auto"
                || current == backend_choice
                || (blocked_kokoro && piper_choice),
            "Voice selection changed; check setup again"
        );
        let cancel = AtomicBool::new(false);
        let mut changes = if choice == "enable" {
            ensure!(
                mic && working,
                "No working recognizer to enable; check setup again"
            );
            vec![]
        } else {
            if piper_choice && let Some(blocker) = piper_blocker() {
                anyhow::bail!(blocker);
            }
            ensure!(
                piper_choice || (choices.iter().any(|(id, _)| *id == choice) && available(choice)),
                "This voice is not available for automatic setup on this system"
            );
            let mut changes = if piper_choice {
                prepare_piper(layout, &config, voice, &cancel, progress, piper_setup)?
            } else {
                prepare(layout, &config, path, choice, &cancel, progress)?
            };
            changes.push(Change::Set {
                path: path.into(),
                value: backend_choice.into(),
            });
            changes
        };
        if mic {
            changes.push(enable());
        }
        settings_store::save_config_checked(layout, scope, &changes, &overlay, |saved| {
            if mic {
                ensure!(saved.voice.stt.enabled, "Dictation is still disabled");
            }
            let backend = if mic {
                serde_json::to_value(saved.voice.stt.backend)?
            } else {
                serde_json::to_value(saved.voice.tts.backend)?
            };
            let backend = backend.as_str().context("Invalid voice backend")?;
            ensure!(
                backend
                    == if choice == "enable" {
                        current
                    } else {
                        backend_choice
                    },
                "The selected voice backend is overridden"
            );
            if let Some(voice) = voice {
                ensure!(
                    saved.voice.tts.piper_model.as_deref()
                        == Some(voice.model(&layout.user_dir).as_path()),
                    "The selected Piper voice is overridden"
                );
            }
            check(saved, backend)
        })?;
        return Ok(json!({"ready": true, "options": []}));
    }
    if !mic && current == "piper" {
        let blocker = piper_blocker();
        return Ok(
            json!({"ready": working, "options": piper_options(), "problem": piper_problem,
            "setupBlocker": blocker.filter(|blocker| Some(blocker.as_str()) != piper_problem)}),
        );
    }
    if blocked_kokoro {
        return Ok(json!({"ready": false, "options": piper_options(),
            "problem": "Kokoro is unavailable on this computer.", "setupBlocker": piper_blocker()}));
    }
    if !mic && current == "auto" && working && !available("kokoro") {
        return Ok(json!({"ready": true, "options": piper_options()}));
    }
    let mut options = Vec::new();
    if enable_only {
        options.push(json!({"id":"enable", "label":"Enable dictation"}));
    } else if !working {
        for (id, name) in choices.iter().copied().filter(|(id, _)| available(id)) {
            options.push(json!({"id": id, "label": format!("Set up {name}")}));
        }
        if !mic && current == "auto" {
            options.extend(piper_options());
        }
        if options.is_empty()
            && current != "auto"
            && let Err(error) = readiness
        {
            return Ok(json!({"ready":false, "options":[],
                "problem":format!("Check {current} in Settings → Voice: {error}")}));
        }
    }
    Ok(json!({"ready": working && !enable_only, "options": options}))
}

/// Recipe ids differ from the serialized backend choices (`espeak` in particular).
pub fn recipe_for(path: &str, value: &str) -> Option<&'static str> {
    match (path, value) {
        ("voice.tts.backend", "piper") => Some("piper"),
        ("voice.tts.backend", "kokoro") => Some("kokoro"),
        ("voice.tts.backend", "espeak") => Some("espeak-ng"),
        ("voice.stt.backend", "whisper-cpp") => Some("whisper-cpp"),
        ("voice.stt.backend", "mlx-whisper") => Some("mlx-whisper"),
        _ => None,
    }
}

fn candidate(config: &Config, id: &str) -> VoiceEnv {
    let mut env = VoiceEnv::from_config(config);
    match id {
        "piper" => env.voice.tts.backend = TtsBackendChoice::Piper,
        "kokoro" => env.voice.tts.backend = TtsBackendChoice::Kokoro,
        "espeak-ng" => env.voice.tts.backend = TtsBackendChoice::Espeak,
        "whisper-cpp" => env.voice.stt.backend = SttBackendChoice::WhisperCpp,
        "mlx-whisper" => env.voice.stt.backend = SttBackendChoice::MlxWhisper,
        _ => unreachable!("validated recipe"),
    }
    env
}

fn nonempty(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn backend_ready(env: &VoiceEnv, id: &str) -> bool {
    match id {
        "piper" => {
            tts::resolve_backend(env).is_ok()
                && env
                    .voice
                    .tts
                    .piper_model
                    .as_deref()
                    .is_some_and(piper_model_ready)
        }
        "espeak-ng" | "kokoro" => tts::resolve_backend(env).is_ok(),
        "whisper-cpp" => {
            stt::resolve_backend(env).is_ok()
                && env
                    .voice
                    .stt
                    .whisper_cpp_model
                    .as_deref()
                    .is_some_and(nonempty)
        }
        "mlx-whisper" => {
            stt::resolve_backend(env).is_ok() && mlx_weights_ready(&env.voice.stt.mlx_whisper_model)
        }
        _ => false,
    }
}

/// Read-only readiness for an exact serialized selection, including Piper's JSON sidecar.
pub fn ready(config: &Config, path: &str, value: &str) -> Result<()> {
    let mut env = VoiceEnv::from_config(config);
    match path {
        "voice.tts.backend" => {
            env.voice.tts.backend =
                serde_json::from_value(serde_json::Value::String(value.into()))?;
            tts::resolve_backend(&env)?;
        }
        "voice.stt.backend" => {
            env.voice.stt.backend =
                serde_json::from_value(serde_json::Value::String(value.into()))?;
            ensure!(
                env.voice.stt.backend != SttBackendChoice::MlxWhisper
                    || cfg!(all(target_os = "macos", target_arch = "aarch64")),
                "mlx-whisper requires macOS on Apple Silicon"
            );
            if matches!(
                stt::resolve_backend(&env)?,
                stt::SttBackend::MlxWhisper { .. }
            ) {
                ensure!(
                    mlx_weights_ready(&env.voice.stt.mlx_whisper_model),
                    "MLX Whisper model setup is incomplete"
                );
                return Ok(());
            }
        }
        _ => anyhow::bail!("not a voice backend setting"),
    }
    if let Some(id) = recipe_for(path, value) {
        ensure!(
            backend_ready(&env, id),
            "voice backend needs a nonempty model (Piper also needs a valid matching .onnx.json file)"
        );
    }
    Ok(())
}

/// Prepare runtime/model paths and return their settings, without saving any configuration.
/// Must run only inside an approved setup job: it may install packages and download weights.
pub fn prepare(
    layout: &Layout,
    config: &Config,
    path: &str,
    value: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<Change>> {
    ensure!(!cancel.load(Ordering::Relaxed), "voice setup cancelled");
    let id = recipe_for(path, value).context("this voice backend has no automatic installer")?;
    ensure!(
        id != "mlx-whisper" || cfg!(all(target_os = "macos", target_arch = "aarch64")),
        "mlx-whisper requires macOS on Apple Silicon; choose whisper-cpp or OpenAI instead"
    );
    if id == "piper" {
        let default_voice = (!config
            .voice
            .tts
            .piper_model
            .as_deref()
            .is_some_and(piper_model_ready))
        .then(|| PIPER_VOICES.first())
        .flatten();
        return prepare_piper(
            layout,
            config,
            default_voice,
            cancel,
            progress,
            &PIPER_SETUP,
        );
    }
    let mut env = candidate(config, id);
    if backend_ready(&env, id) {
        progress("voice backend is already ready");
        return Ok(vec![]);
    }
    if id == "kokoro" {
        run::install(id, &deps::Env::for_layout(layout), cancel, progress)?;
        return Ok(vec![]);
    }
    let (program, default, setting) = match id {
        "espeak-ng" => (
            &env.voice.tts.espeak_program,
            "espeak-ng",
            "voice.tts.espeak_program",
        ),
        "whisper-cpp" => (
            &env.voice.stt.whisper_cpp_program,
            "whisper-cli",
            "voice.stt.whisper_cpp_program",
        ),
        "mlx-whisper" => (
            &env.voice.stt.mlx_whisper_program,
            "mlx_whisper",
            "voice.stt.mlx_whisper_program",
        ),
        _ => unreachable!(),
    };
    if id == "whisper-cpp"
        && let Some(model) = &env.voice.stt.whisper_cpp_model
    {
        ensure!(
            nonempty(model) || model == &deps::whisper_model_path(&layout.user_dir),
            "The configured Whisper.cpp model is missing or empty. Check Settings → Voice."
        );
    }
    let location = if let Some(location) = process::voice_program(&layout.user_dir, id, program) {
        location
    } else {
        ensure!(
            program == Path::new(default),
            "configured executable {} is unavailable; fix {setting} or reset it to {default} before installing",
            program.display()
        );
        let deps_env = deps::Env::for_layout(layout);
        // Installation returns its executable without changing any settings layer.
        run::install_with_requirements(id, &deps_env, cancel, progress)?
    };
    let mut changes = Vec::new();
    match id {
        "whisper-cpp" => {
            env.voice.stt.whisper_cpp_program = location.clone();
            let model = match env.voice.stt.whisper_cpp_model.as_deref() {
                Some(model) if nonempty(model) => model.to_path_buf(),
                _ => run::ensure_whisper_model(&layout.user_dir, cancel, progress)?,
            };
            progress(&run::health_with_cancel(
                id,
                &location,
                Some(&model),
                cancel,
            )?);
            env.voice.stt.whisper_cpp_model = Some(model.clone());
            changes.push(Change::Set {
                path: "voice.stt.whisper_cpp_model".into(),
                value: toml::Value::String(model.display().to_string()),
            });
        }
        "espeak-ng" => {
            progress(&run::health_with_cancel(id, &location, None, cancel)?);
            env.voice.tts.espeak_program = location.clone();
        }
        "mlx-whisper" => {
            let python = adjacent_python(&location)?;
            // Upstream's loader resolves local directories or downloads a repository to the
            // standard Hugging Face cache, then validates and loads its weights without audio.
            // https://github.com/ml-explore/mlx-examples/blob/main/whisper/mlx_whisper/load_models.py
            progress("preparing the configured MLX Whisper model (may download weights)");
            run::run_step(
                &Step {
                    program: python.display().to_string(),
                    args: vec![
                        "-c".into(),
                        "import sys; from mlx_whisper.load_models import load_model; load_model(sys.argv[1])".into(),
                        env.voice.stt.mlx_whisper_model.clone(),
                    ],
                    env: vec![],
                },
                cancel,
                progress,
            )?;
            env.voice.stt.mlx_whisper_program = location.clone();
        }
        _ => unreachable!(),
    }
    ensure!(!cancel.load(Ordering::Relaxed), "voice setup cancelled");
    ensure!(
        backend_ready(&env, id),
        "voice backend is still unavailable after setup"
    );
    changes.push(Change::Set {
        path: setting.into(),
        value: toml::Value::String(location.display().to_string()),
    });
    Ok(changes)
}

fn prepare_piper(
    layout: &Layout,
    config: &Config,
    voice: Option<&PiperVoice>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
    setup: &PiperSetup,
) -> Result<Vec<Change>> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Voice setup was cancelled."
    );
    let mut env = candidate(config, "piper");
    let program = (setup.locate)(&env);
    if let Some(problem @ (tts::PIPER_CUSTOM_VOICE_MISSING | tts::PIPER_CUSTOM_PROGRAM_MISSING)) =
        tts::piper_setup_problem(&env, program.is_some())
    {
        anyhow::bail!(problem);
    }
    ensure!(
        voice.is_some()
            || env
                .voice
                .tts
                .piper_model
                .as_deref()
                .is_some_and(piper_model_ready),
        "Choose a Piper voice in Desktop Voice settings, or configure voice.tts.piper_model."
    );
    let write_program = env.voice.tts.piper_program == Path::new("piper")
        && config
            .setting_sources
            .get("voice.tts.piper_program")
            .is_none_or(|source| *source == "default");
    if program.is_some() && voice.is_none() && !write_program {
        return Ok(vec![]);
    }
    let _lock = lock_piper_setup(&layout.user_dir)?;
    let program = match program {
        Some(program) => program,
        None => {
            if let Some(blocker) = deps::plan::piper_install_blocker() {
                anyhow::bail!(blocker);
            }
            progress("Installing Piper and its runtime");
            (setup.install)("piper", &deps::Env::for_layout(layout), cancel, progress)
                .context("Could not install Piper. Check your internet connection and try again.")?
        }
    };
    let mut changes = Vec::new();
    if let Some(voice) = voice {
        let model = ensure_piper_model(layout, &program, voice, cancel, progress, setup.download)?;
        changes.push(Change::Set {
            path: "voice.tts.piper_model".into(),
            value: model.display().to_string().into(),
        });
        env.voice.tts.piper_model = Some(model);
    } else if let Some(model) = env.voice.tts.piper_model.as_deref() {
        probe_piper_model(&program, model, cancel, progress)
            .context("Piper could not speak with the configured voice.")?;
    }
    // An explicit program (even the name `piper`) stays untouched. For the implicit
    // default, insert the resolved path only if neither layer set one during setup.
    if write_program {
        changes.push(Change::Insert {
            path: "voice.tts.piper_program".into(),
            value: program.display().to_string().into(),
        });
    }
    env.voice.tts.piper_program = program;
    ensure!(
        !cancel.load(Ordering::Relaxed),
        "Voice setup was cancelled."
    );
    ensure!(
        backend_ready(&env, "piper"),
        "Piper is still unavailable after setup."
    );
    Ok(changes)
}

fn download_piper_voice(
    voice: &PiperVoice,
    model: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<()> {
    // Pin both files to the same revision and verify both upstream artifacts.
    for (suffix, file, (bytes, sha)) in [
        ("onnx", model.to_owned(), voice.onnx),
        (
            "onnx.json",
            model.with_added_extension("json"),
            voice.config,
        ),
    ] {
        run::download_to(
            &format!("https://huggingface.co/{}.{suffix}", voice.source),
            &file,
            bytes,
            cancel,
            progress,
        )
        .context(
            "Could not download the Piper voice. Check your internet connection and try again.",
        )?;
        ensure!(
            std::fs::metadata(&file)?.len() == bytes
                && crate::runtime::fingerprint::sha256_file(&file)? == sha,
            "The Piper voice download failed verification. Try again."
        );
    }
    Ok(())
}

fn ensure_piper_model(
    layout: &Layout,
    program: &Path,
    voice: &PiperVoice,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
    download: Download,
) -> Result<PathBuf> {
    use std::fs;
    let model = voice.model(&layout.user_dir);
    let dir = model.parent().expect("Piper cache directory");
    if piper_model_ready(&model) {
        probe_piper_model(program, &model, cancel, progress)?;
        return Ok(model);
    }
    let staging = tempfile::tempdir_in(dir)?;
    let staged = staging
        .path()
        .join(model.file_name().expect("Piper model filename"));
    progress(&format!("Downloading the Piper voice: {}", voice.label));
    download(voice, &staged, cancel, progress)?;
    ensure!(
        piper_model_ready(&staged),
        "Piper’s download did not contain a usable model and matching JSON. Try again."
    );
    progress("Verifying the Piper voice");
    probe_piper_model(program, &staged, cancel, progress)
        .context("Could not verify the downloaded Piper voice. Try again.")?;
    ensure!(!cancel.load(Ordering::Acquire), "Piper setup cancelled");

    // Publish the ONNX file last. If replacing a partial managed download, move its
    // old files aside and restore them on error; never touch any custom voice path.
    let paths = [model.with_added_extension("json"), model.clone()];
    let mut moved = Vec::new();
    let mut published = Vec::new();
    let result = (|| -> Result<()> {
        for (i, path) in paths.iter().enumerate().rev() {
            match fs::symlink_metadata(path) {
                Ok(meta) => {
                    ensure!(
                        meta.is_file(),
                        "Piper’s managed voice path is not a regular file"
                    );
                    let backup = staging.path().join(format!("previous-{i}"));
                    fs::rename(path, &backup)?;
                    moved.push((path, backup));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        for path in &paths {
            fs::rename(staging.path().join(path.file_name().unwrap()), path)?;
            published.push(path);
        }
        Ok(())
    })();
    if let Err(error) = result {
        let rollback = (|| -> std::io::Result<()> {
            for path in published.into_iter().rev() {
                fs::remove_file(path)?;
            }
            for (path, backup) in moved.into_iter().rev() {
                fs::rename(backup, path)?;
            }
            Ok(())
        })();
        if let Err(rollback) = rollback {
            return Err(error.context(format!(
                "Could not restore the previous Piper cache ({rollback}); staging kept at {}",
                staging.keep().display()
            )));
        }
        return Err(error.context("Could not save the downloaded Piper voice"));
    }
    Ok(model)
}

fn lock_piper_setup(home: &Path) -> Result<std::fs::File> {
    use std::fs;
    let dir = crate::config::paths::piper_models_dir(home);
    fs::create_dir_all(&dir)?;
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("setup.lock"))?;
    lock.try_lock()
        .map_err(std::io::Error::from)
        .context("Piper setup is already running. Wait a moment and try again.")?;
    Ok(lock)
}

fn probe_piper_model(
    program: &Path,
    model: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<()> {
    progress("Testing Piper speech");
    let temp = tempfile::tempdir()?;
    let output = temp.path().join("probe.wav");
    let spec = process::CommandSpec::new(program)
        .arg("--model")
        .arg(model)
        .arg("--output_file")
        .arg(&output);
    process::run(
        &spec,
        Some(b"Piper is ready.\n"),
        cancel,
        run::PROBE_TIMEOUT,
    )?;
    let wav = std::fs::read(output)?;
    ensure!(
        wav.len() > 44 && &wav[..4] == b"RIFF" && &wav[8..12] == b"WAVE",
        "Piper did not produce speech audio."
    );
    Ok(())
}

// The catalog's cache helper is crate-private and its snapshot validator is for language
// models. Whisper also supports weights.npz, so validate only Whisper's documented layout.
fn hf_cache() -> Option<PathBuf> {
    let env = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    env("HF_HUB_CACHE")
        .or_else(|| env("HUGGINGFACE_HUB_CACHE"))
        .or_else(|| {
            env("HF_HOME")
                .or_else(|| {
                    env("XDG_CACHE_HOME")
                        .or_else(|| crate::config::paths::home_dir().map(|p| p.join(".cache")))
                        .map(|p| p.join("huggingface"))
                })
                .map(|p| p.join("hub"))
        })
}

pub(crate) fn mlx_weights_ready(model: &str) -> bool {
    mlx_model_ready(model, hf_cache().as_deref())
}

fn mlx_model_ready(model: &str, cache: Option<&Path>) -> bool {
    let complete = |path: &Path| {
        std::fs::read(path.join("config.json"))
            .ok()
            .is_some_and(|bytes| {
                serde_json::from_slice::<serde_json::Value>(&bytes).is_ok_and(|v| {
                    v.get("n_mels")
                        .and_then(|v| v.as_u64())
                        .is_some_and(|n| n > 0)
                })
            })
            && ["model.safetensors", "weights.safetensors", "weights.npz"]
                .iter()
                .any(|file| nonempty(&path.join(file)))
    };
    if Path::new(model).is_dir() {
        return complete(Path::new(model));
    }
    if super::vision_models::validate_repo(model).is_err() {
        return false;
    }
    let Some(cache) = cache else {
        return false;
    };
    let repo = cache.join(format!("models--{}", model.replace('/', "--")));
    let Ok(revision) = std::fs::read_to_string(repo.join("refs/main")) else {
        return false;
    };
    let revision = revision.trim();
    // Do not follow arbitrary paths from cache metadata, or treat another cached revision
    // as the model the backend would actually resolve (the default revision is main).
    !revision.is_empty()
        && revision.len() <= 64
        && revision.bytes().all(|b| b.is_ascii_hexdigit())
        && complete(&repo.join("snapshots").join(revision))
}

/// Use the package's own environment for MLX Whisper, not an unrelated Python on PATH.
fn adjacent_python(program: &Path) -> Result<PathBuf> {
    let resolved = std::fs::canonicalize(program)
        .with_context(|| format!("resolving {}", program.display()))?;
    let bin = resolved
        .parent()
        .context("voice executable has no parent directory")?;
    ["python3", "python", "python.exe"]
        .into_iter()
        .map(|name| bin.join(name))
        .find(|p| process::which(p).is_some())
        .context("voice model preparation needs Python from this backend's installation")
}

#[cfg(test)]
mod tests;
