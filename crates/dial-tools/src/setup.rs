//! Local MLX setup shared by the CLI and guided provider UI.
pub mod deps;
pub mod embeddings;
pub mod memory;
pub mod vision_models;
pub mod voice;
use crate::config::paths::Layout;
use crate::config::settings_store::{self, Scope};
use crate::config::types::Config;
use anyhow::{Context, Result, ensure};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const WORKER: &str = include_str!("../../../runtimes/python/dial_worker.py");
const PEFT_WORKER: &str = include_str!("../../../runtimes/python/dial_peft_worker.py");
const LORA_EXPORT: &str = include_str!("../../../runtimes/python/dial_lora_export.py");
const STEERING: &str = include_str!("../../../runtimes/python/dial_steering.py");
const WEIGHTS: &str = include_str!("../../../runtimes/python/dial_weights.py");
const PYPROJECT: &str = include_str!("../../../runtimes/python/pyproject.toml");
const UV_LOCK: &[u8] = include_bytes!("../../../runtimes/python/uv.lock");
/// Git install spec for the experimental HorizonKV (ashhart/HKV) MLX offload package.
pub const HORIZON_KV_PACKAGE: &str = "git+https://github.com/ashhart/HKV.git";

/// Preview or run the official Glimmer pull. Runtime installation is a separate approval.
pub fn muse_glimmer(confirmed: bool) -> Result<String> {
    use crate::llm::local_format::{MUSE_DOWNLOAD_REVISION, MUSE_REPO, muse_models, muse_server};
    use std::process::{Command, Stdio};

    let program = muse_server().context("Install Muse Inference before downloading Glimmer")?;
    let cache = crate::config::paths::hf_cache().context("No Hugging Face cache directory")?;
    if muse_models(&cache).next().is_some() {
        return Ok("Muse Glimmer 1.5 is already set up.".into());
    }
    ensure!(
        deps::run::muse_host_supported(),
        "Use an external Muse Inference server on this system"
    );
    if !confirmed {
        return Ok(format!(
            "Method: {} pull glimmer_1_5\nDownload 16–18 GB from meta-models/Muse-Glimmer-1.5-30B-ExecuTorch into {}. This also changes the Muse CLI's default model. Requires Apple Silicon (macOS 26.2+) or Linux with NVIDIA CUDA.\nConfirm with dial doctor --fix muse-glimmer --yes",
            program.display(),
            cache.display()
        ));
    }
    // rc5's bundled revision no longer exists. Override only this pull, retaining
    // Muse's export selection and checksum verification even for existing installs.
    use std::io::Write;
    let mut catalog = tempfile::NamedTempFile::new()?;
    write!(
        catalog,
        include_str!("setup/glimmer.yaml"),
        repo = MUSE_REPO,
        revision = MUSE_DOWNLOAD_REVISION,
    )?;
    let status = Command::new(program)
        .args(["pull", "glimmer_1_5"])
        .env("HF_HUB_CACHE", &cache)
        .env("MUSE_INFERENCE_CATALOG", catalog.path())
        .stdin(Stdio::null())
        .status()
        .context("Starting Muse Glimmer download")?;
    ensure!(status.success(), "Muse Glimmer download failed ({status})");
    ensure!(
        muse_models(&cache).next().is_some(),
        "Muse did not download a supported Glimmer 1.5 text export. Check the runtime version (0.1.0rc5) or connect to an external Muse server."
    );
    Ok("Muse Glimmer 1.5 is ready to select.".into())
}

fn write_runtime_manifest(dir: &std::path::Path) -> Result<()> {
    settings_store::write_private(&dir.join("pyproject.toml"), PYPROJECT.as_bytes())?;
    settings_store::write_private(&dir.join("uv.lock"), UV_LOCK)
}

/// Keep the managed workers aligned with the binary without reinstalling Python packages.
/// Explicit custom worker paths are never replaced.
pub fn refresh_worker(config: &Config) -> Result<()> {
    let python_dir = crate::config::paths::python_dir(&config.user_dir);
    let managed = python_dir.join("dial_worker.py");
    if config.worker == managed {
        crate::platform::atomic::private_dir(&python_dir)?;
    }
    if config.worker == managed
        && std::fs::read(&managed).ok().as_deref() != Some(WORKER.as_bytes())
    {
        settings_store::write_private(&managed, WORKER.as_bytes())?;
    }
    if config.worker == managed {
        for (name, source) in [
            ("dial_peft_worker.py", PEFT_WORKER),
            ("dial_lora_export.py", LORA_EXPORT),
            ("dial_steering.py", STEERING),
            ("dial_weights.py", WEIGHTS),
        ] {
            let path = python_dir.join(name);
            if std::fs::read(&path).ok().as_deref() != Some(source.as_bytes()) {
                settings_store::write_private(&path, source.as_bytes())?;
            }
        }
    }
    Ok(())
}

/// uv writes absolute interpreter paths, so build at the final location. Keep the
/// previous locked environment intact until the new one passes its import checks.
fn replace_runtime<T>(
    dir: &std::path::Path,
    workers: bool,
    install: impl FnOnce() -> Result<T>,
) -> Result<T> {
    use std::fs;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("setup.lock"))?;
    lock.try_lock()
        .map_err(std::io::Error::from)
        .context("another MLX installation is running")?;
    let mut files = vec![".venv", "pyproject.toml", "uv.lock"];
    if workers {
        files.extend([
            "dial_worker.py",
            "dial_peft_worker.py",
            "dial_lora_export.py",
            "dial_steering.py",
            "dial_weights.py",
        ]);
    }
    let backup = tempfile::Builder::new()
        .prefix("mlx-previous-")
        .tempdir_in(dir)?;
    let mut staged = Vec::new();
    let attempt = (|| {
        for name in files {
            let path = dir.join(name);
            match path.symlink_metadata() {
                Ok(meta) => {
                    let managed = if name == ".venv" {
                        meta.is_dir() && path.join("pyvenv.cfg").is_file()
                    } else {
                        meta.is_file()
                    };
                    ensure!(
                        managed,
                        "refusing to replace unexpected MLX runtime entry {}",
                        path.display()
                    );
                    fs::rename(&path, backup.path().join(name))?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
            staged.push(name);
        }
        install()
    })();
    if let Err(error) = attempt {
        let restore = (|| -> std::io::Result<()> {
            for name in staged.into_iter().rev() {
                let path = dir.join(name);
                match fs::rename(&path, backup.path().join(format!("failed-{name}"))) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    other => other?,
                }
                let old = backup.path().join(name);
                if old.try_exists()? {
                    fs::rename(old, path)?;
                }
            }
            Ok(())
        })();
        if let Err(problem) = restore {
            return Err(error.context(format!(
                "MLX rollback failed: {problem}; backup kept at {}",
                backup.keep().display()
            )));
        }
        return Err(error.context("MLX setup failed; previous runtime state restored"));
    }
    attempt
}

/// Cancellable installer shared by CLI setup and the interactive background worker.
pub fn ensure_runtime_with(
    layout: &Layout,
    cancel: &AtomicBool,
    progress: &dyn Fn(&str),
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::SeqCst),
        "runtime installation cancelled"
    );
    ensure!(
        cfg!(target_os = "macos") && cfg!(target_arch = "aarch64"),
        "the Python MLX runtime (for MLX models, training and steering) requires macOS on Apple Silicon; GGUF models run on llama.cpp and need no runtime install. Use /providers to configure a hosted or OpenAI-compatible provider"
    );
    progress("Preparing the local MLX runtime…");
    let dir = crate::config::paths::python_dir(&layout.user_dir);
    crate::platform::atomic::private_dir(&dir)?;
    replace_runtime(&dir, true, || {
        settings_store::write_private(&dir.join("dial_worker.py"), WORKER.as_bytes())?;
        settings_store::write_private(&dir.join("dial_peft_worker.py"), PEFT_WORKER.as_bytes())?;
        settings_store::write_private(&dir.join("dial_lora_export.py"), LORA_EXPORT.as_bytes())?;
        settings_store::write_private(&dir.join("dial_steering.py"), STEERING.as_bytes())?;
        settings_store::write_private(&dir.join("dial_weights.py"), WEIGHTS.as_bytes())?;
        write_runtime_manifest(&dir)?;
        let env = deps::Env::for_layout(layout);
        let uv_recipe = deps::recipe("uv").expect("registered uv");
        let uv = match deps::locate(uv_recipe, &env) {
            Some(path) => path,
            None => {
                progress("Installing uv for the local Python runtime…");
                deps::run::install("uv", &env, cancel, &mut |line| progress(line))
                    .context("installing uv before setting up the MLX runtime")?
            }
        };
        progress("Installing locked MLX dependencies with uv…");
        let mut command = std::process::Command::new(uv);
        command
            .args(["sync", "--locked", "--no-dev", "--project"])
            .arg(&dir)
            .env("UV_PROJECT_ENVIRONMENT", dir.join(".venv"))
            .env("UV_NO_CONFIG", "1");
        let timeout = Duration::from_secs(900);
        let output = crate::runtime::process::run(
            command,
            None,
            timeout,
            1024 * 1024,
            cancel,
            &mut |_, bytes| {
                progress(&String::from_utf8_lossy(bytes));
            },
        )
        .map_err(anyhow::Error::msg)
        .context("installing local MLX runtime; uv and network access are required")?;
        ensure!(
            output.success(),
            "{}",
            output.failure("installing local MLX runtime", timeout)
        );
        progress("Checking MLX text and vision imports…");
        deps::run::health_with_cancel("mlx-runtime", &dir.join(".venv/bin/python"), None, cancel)?;
        ensure!(
            !cancel.load(Ordering::SeqCst),
            "runtime installation cancelled"
        );
        Ok(())
    })
}

/// Install the optional `horizonkv` package into Dial's private MLX Python environment.
pub fn install_horizon_kv_with(
    layout: &Layout,
    cancel: &AtomicBool,
    progress: &dyn Fn(&str),
) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::SeqCst),
        "HorizonKV installation cancelled"
    );
    ensure!(
        cfg!(target_os = "macos") && cfg!(target_arch = "aarch64"),
        "HorizonKV (ashhart/HKV) requires macOS on Apple Silicon with Dial's local MLX runtime"
    );
    let dir = crate::config::paths::python_dir(&layout.user_dir);
    let python = dir.join(".venv").join("bin").join("python");
    ensure!(
        python.is_file(),
        "Dial's local MLX Python environment is not set up at {}",
        python.display()
    );
    let env = deps::Env::for_layout(layout);
    let uv_recipe = deps::recipe("uv").expect("registered uv");
    let uv = match deps::locate(uv_recipe, &env) {
        Some(path) => path,
        None => {
            progress("Installing uv for HorizonKV…");
            deps::run::install("uv", &env, cancel, &mut |line| progress(line))
                .context("installing uv before setting up HorizonKV")?
        }
    };
    progress("Installing HorizonKV (ashhart/HKV) into Dial's MLX runtime…");
    let mut command = std::process::Command::new(uv);
    command
        .args(["pip", "install", "--python"])
        .arg(&python)
        .arg(HORIZON_KV_PACKAGE)
        .env("UV_NO_CONFIG", "1");
    let timeout = Duration::from_secs(600);
    let output = crate::runtime::process::run(
        command,
        None,
        timeout,
        1024 * 1024,
        cancel,
        &mut |_, bytes| {
            progress(&String::from_utf8_lossy(bytes));
        },
    )
    .map_err(anyhow::Error::msg)
    .context("installing HorizonKV; uv, git, and network access are required")?;
    ensure!(
        output.success(),
        "{}",
        output.failure("installing HorizonKV", timeout)
    );
    Ok(())
}

/// Prepare the exact requested candidate before publishing any model settings. A project
/// override must not cause setup to verify a different model than the one being saved.
fn select_model(
    layout: &Layout,
    model: &str,
    prepare: impl FnOnce(&Config) -> Result<serde_json::Value>,
) -> Result<serde_json::Value> {
    let config = settings_store::load_config(layout, &toml::Table::new())?;
    let selection = crate::llm::model_config::ModelSelection {
        provider: "mlx".into(),
        model: model.into(),
        ..Default::default()
    };
    let changes = crate::config::selection::changes(&config, &selection, "main")?;
    let candidate = settings_store::preview_model_config(layout, Scope::Global, &changes, "main")?;
    ensure!(
        candidate.model == model && candidate.endpoint.is_none(),
        "setup did not resolve the requested local model"
    );
    let caps = prepare(&candidate)?;
    ensure!(
        caps["inference"] == true,
        "model is not supported: {}",
        caps["reason"]
    );
    settings_store::save_model_config(layout, Scope::Global, &changes, "main")?;
    Ok(caps)
}

/// `capabilities` probes a model's capabilities once its runtime is installed; the caller supplies
/// the learn-layer probe so this tools-layer module does not depend on `learn`.
pub fn run(
    layout: &Layout,
    model: Option<&str>,
    capabilities: impl Fn(&Config) -> Result<serde_json::Value>,
) -> Result<()> {
    let prepare_runtime = || {
        ensure_runtime_with(layout, &AtomicBool::new(false), &|line| {
            if !line.trim().is_empty() {
                eprintln!("{}", line.trim_end());
            }
        })
        .context("MLX runtime setup failed; retry with `dial setup` after resolving the error")
    };
    let prepare = |config: &Config| {
        use crate::llm::{
            catalog, download,
            local_format::{self, LocalFormat},
        };
        let resolved = match catalog::resolve_local_model(&config.model) {
            Ok(local) => local,
            Err(_)
                if !std::path::Path::new(&config.model).exists()
                    && download::is_repo_id(&config.model) =>
            {
                let env = deps::Env::for_layout(layout);
                let mut python =
                    download::hub_python_in(&layout.user_dir, &config.python, &env.path);
                if !python.is_file() {
                    python = deps::run::install_with_requirements(
                        download::HUB_HELPER,
                        &env,
                        &AtomicBool::new(false),
                        &mut |line| eprintln!("{line}"),
                    )?;
                }
                eprintln!("preparing {} (first run downloads weights)…", config.model);
                download::ensure_local_model_with(
                    &python,
                    &config.model,
                    &download::Choice::Setup,
                    &AtomicBool::new(false),
                    &|line| eprintln!("{line}"),
                )?
            }
            Err(error) => return Err(error),
        };
        if local_format::detect(std::path::Path::new(&resolved)) != Some(LocalFormat::Gguf) {
            prepare_runtime()?;
        }
        capabilities(config)
    };
    if let Some(model) = model {
        let caps = select_model(layout, model, prepare)?;
        println!("ready: {model}\nlora: {}", caps["lora"]);
    } else {
        let config = settings_store::load_config(layout, &toml::Table::new())?;
        if config.model.trim().is_empty() || !config.runs_dial_mlx() {
            prepare_runtime()?;
            eprintln!(
                "MLX environment ready. Run dial and select a model, or dial setup --model <mlx-model-id>."
            );
        } else {
            let caps = prepare(&config)?;
            ensure!(
                caps["inference"] == true,
                "model is not supported: {}",
                caps["reason"]
            );
            println!("ready: {}\nlora: {}", config.model, caps["lora"]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
