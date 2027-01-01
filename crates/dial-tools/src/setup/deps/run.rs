//! Runs one plan, health-checks the result, and reports the installed location. Nothing here
//! writes config; the caller saves settings only after [`install`] returns `Ok`.

use super::plan::{Plan, Step, plan};
use super::prebuilt;
use super::{
    BUN_MIN, Env, NODE_MIN, Recipe, Status, WHISPER_MODEL_BYTES, WHISPER_MODEL_SHA256,
    WHISPER_MODEL_URL, is_ready, locate, recipe, report, settings_for, whisper_model_path,
};
use crate::config::voice::{SttBackendChoice, TtsBackendChoice};
use crate::runtime::fingerprint::sha256_file;
use crate::runtime::process::{self, Stream};
use anyhow::ensure;
use anyhow::{Context, Result, bail};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Hard stop for one install step; npm and uv can take minutes on a cold cache.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(900);
/// Hard stop for one download. Ollama's largest archive is 1.8 GB, which needs 4 Mbit/s to finish.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(3600);
/// Hard stop for one health probe.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Runs one step, forwarding each output line to `progress`. Stops when `cancel` is set or
/// the step runs past [`STEP_TIMEOUT`]. A non-zero exit is an error with the last output line.
pub fn run_step(step: &Step, cancel: &AtomicBool, progress: &mut dyn FnMut(&str)) -> Result<()> {
    progress(&format!("$ {}", step.display()));
    let mut command = Command::new(&step.program);
    command
        .args(&step.args)
        .envs(step.env.iter().map(|(k, v)| (k, v)));
    let mut pending = [Vec::new(), Vec::new()];
    let mut last = String::new();
    let mut emit = |bytes: &[u8]| {
        let text = String::from_utf8_lossy(bytes);
        let line = text.trim_end();
        if !line.is_empty() {
            progress(line);
            last.clear();
            last.push_str(line);
        }
    };
    // Keep stdout and stderr line fragments separate; an installer emitting no newlines
    // must not grow an unbounded buffer or delay cancellation.
    let result = process::run(
        command,
        None,
        STEP_TIMEOUT,
        0,
        cancel,
        &mut |stream, bytes| {
            let line = &mut pending[usize::from(matches!(stream, Stream::Stderr))];
            for &byte in bytes {
                if byte == b'\n' {
                    emit(line);
                    line.clear();
                } else {
                    line.push(byte);
                    if line.len() >= 16 * 1024 {
                        emit(line);
                        line.clear();
                    }
                }
            }
        },
    )
    .map_err(anyhow::Error::msg)
    .with_context(|| format!("starting {}; is it installed?", step.program))?;
    for line in pending {
        emit(&line);
    }
    if !result.success() {
        let error = result.failure(&step.display(), STEP_TIMEOUT);
        if !last.is_empty() && result.stderr.is_empty() && !result.cancelled && !result.timed_out {
            bail!("{error}: {last}");
        }
        bail!("{error}");
    }
    Ok(())
}

/// Runs a plan's steps in order and stops at the first failure. Creates Dial's install
/// directory only when the plan targets one.
pub fn run_plan(plan: &Plan, cancel: &AtomicBool, progress: &mut dyn FnMut(&str)) -> Result<()> {
    if super::source_build::is_source_plan(plan) {
        return super::source_build::run(plan, cancel, progress);
    }
    if plan.destination.is_absolute() {
        std::fs::create_dir_all(&plan.destination)
            .with_context(|| format!("creating {}", plan.destination.display()))?;
    }
    if let Some(fetch) = &plan.fetch {
        ensure!(
            fetch.also.iter().all(|also| also.dest == fetch.dest),
            "downloads for one install must share its directory"
        );
        let assets: Vec<_> = std::iter::once(fetch)
            .chain(&fetch.also)
            .map(|fetch| &fetch.asset)
            .collect();
        prebuilt::fetch_together(&assets, &fetch.dest, cancel, progress)?;
    }
    for step in &plan.steps {
        run_step(step, cancel, progress)?;
    }
    Ok(())
}

/// Runs a short probe bounded by [`PROBE_TIMEOUT`] and returns its trimmed stdout.
fn probe(program: &Path, args: &[&str], cancel: &AtomicBool) -> Result<String> {
    let mut command = Command::new(program);
    if args == ["--version"] {
        crate::tools::exec::kernel::strip_runtime_injection(&mut command);
        if let Some(parent) = program.parent().filter(|p| p.is_absolute()) {
            command.current_dir(parent);
        }
    }
    command.args(args);
    if let Some(path) = super::private_node_path(program) {
        command.env("PATH", path);
    }
    let result = process::run(
        command,
        None,
        PROBE_TIMEOUT,
        1024 * 1024,
        cancel,
        &mut |_, _| {},
    )
    .map_err(anyhow::Error::msg)
    .with_context(|| format!("starting {}", program.display()))?;
    ensure!(
        result.success(),
        "{}",
        result.failure(&program.display().to_string(), PROBE_TIMEOUT)
    );
    ensure!(
        result.stdout.len() == result.stdout_total && !result.output_incomplete,
        "incomplete probe output from {}",
        program.display()
    );
    Ok(String::from_utf8_lossy(&result.stdout).trim().to_owned())
}

/// Parses `1.3.14` or `bun 1.3.14` into a comparable triple.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let token = text
        .split_whitespace()
        .find(|part| part.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = token.split('.').map(|part| {
        part.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u64>()
            .ok()
    });
    Some((
        parts.next()??,
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
    ))
}

/// Confirms a dependency works, not just that a file exists. Probes are short and bounded so a
/// stuck tool cannot hang the UI. Returns a one-line description of what answered.
pub fn health(id: &str, location: &Path, model: Option<&Path>) -> Result<String> {
    health_with_cancel(id, location, model, &AtomicBool::new(false))
}

pub(in crate::setup) fn health_with_cancel(
    id: &str,
    location: &Path,
    model: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<String> {
    let probe = |program: &Path, args: &[&str]| probe(program, args, cancel);
    match id {
        "uv" => {
            let out = probe(location, &["--version"])?;
            ensure!(
                out.strip_prefix("uv ").and_then(parse_version).is_some(),
                "could not read the uv version"
            );
            Ok(out)
        }
        "bun" => {
            let version = parse_version(&probe(location, &["--version"])?)
                .context("could not read the Bun version")?;
            if version < BUN_MIN {
                bail!(
                    "Bun {}.{}.{} is older than the required {}.{}.{}",
                    version.0,
                    version.1,
                    version.2,
                    BUN_MIN.0,
                    BUN_MIN.1,
                    BUN_MIN.2
                );
            }
            Ok(format!("Bun {}.{}.{}", version.0, version.1, version.2))
        }
        "node" => {
            let out = probe(location, &["--version"])?;
            let version = parse_version(out.trim_start_matches('v'))
                .context("could not read the Node.js version")?;
            if version < NODE_MIN {
                bail!(
                    "Node.js {}.{}.{} is older than the required {}.{}.{}",
                    version.0,
                    version.1,
                    version.2,
                    NODE_MIN.0,
                    NODE_MIN.1,
                    NODE_MIN.2
                );
            }
            Ok(format!("Node.js {}.{}.{}", version.0, version.1, version.2))
        }
        "espeak-ng" => {
            let data = crate::voice::tts::espeak_data_dir(location);
            let mut args = vec!["-q", "-x"];
            if let Some(dir) = &data {
                args.extend([
                    "--path",
                    dir.to_str().context("non-UTF-8 eSpeak data path")?,
                ]);
            }
            args.push("hello");
            let phonemes =
                probe(location, &args).map_err(
                    |error| match super::espeak::probe_failure_hint() {
                        Some(hint) => error.context(hint),
                        None => error,
                    },
                )?;
            ensure!(!phonemes.is_empty(), "eSpeak returned no phonemes");
            Ok("eSpeak voice data verified".into())
        }
        // jdtls has no version flag and starts a server for unknown ones; its Python launcher
        // answers --help (argparse) without starting Java, which proves the launcher runs.
        "jdtls" => {
            let out = probe(location, &["--help"])?;
            ensure!(
                out.to_ascii_lowercase().contains("usage"),
                "the jdtls launcher printed no usage text"
            );
            Ok("jdtls launcher answered".into())
        }
        // ElixirLS' launcher ignores arguments and starts the server. Its elixir_check script runs
        // the same launcher chain (shell setup, Elixir, the installed build), then exits.
        "elixir-ls" => {
            let real = location
                .canonicalize()
                .unwrap_or_else(|_| location.to_path_buf());
            let check = real.with_file_name(if cfg!(windows) {
                "elixir_check.bat"
            } else {
                "elixir_check.sh"
            });
            ensure!(
                check.is_file(),
                "no elixir_check script beside the ElixirLS launcher {}",
                real.display()
            );
            probe(&check, &[]).map(|_| "ElixirLS launcher started Elixir".into())
        }
        // FFmpeg's tools reject --version. Check the ffprobe beside it too when there is one.
        "ffmpeg" => {
            let out = probe(location, &["-version"])?;
            if let Some(ffprobe) =
                crate::platform::fs::executable_candidate(&location.with_file_name("ffprobe"))
            {
                probe(&ffprobe, &["-version"])?;
            }
            Ok(out.lines().next().unwrap_or("FFmpeg available").to_owned())
        }
        // helm_ls has no --version flag; its `version` subcommand prints the build.
        "helm_ls" => probe(location, &["version"]).map(|out| {
            out.lines()
                .next()
                .unwrap_or("helm_ls version available")
                .to_owned()
        }),
        // These CLIs expose --help (or non-standard --version output). A version probe rejects a
        // healthy installation before the picker can start serving models or voices.
        "piper" | "mlx-whisper" | "vllm-mlx" | "vllm" | "sglang" | "exl3" | "mistral-rs"
        | "ik-llama" | "atomic-engine" | "muse-inference" => {
            probe(location, &["--help"]).map(|_| format!("{id} CLI available"))
        }
        crate::llm::download::HUB_HELPER => {
            let out = probe(location, &["-I", "-c", crate::llm::download::HUB_PROBE])?;
            ensure!(out == "hub-ready", "incompatible Hugging Face client");
            Ok("Hugging Face client imports".into())
        }
        "mlx-runtime" => probe(location, &["-I", "-c", "import mlx.core, mlx_lm, mlx_vlm"])
            .map(|_| "MLX text and vision imports verified".into()),
        "horizon-kv" => probe(
            location,
            &[
                "-c",
                "import horizonkv; assert callable(getattr(horizonkv, 'attach', None))",
            ],
        )
        .map(|_| "HorizonKV imports".into()),
        "whisper-cpp" => {
            let model = model.context("whisper.cpp needs its model; run setup again")?;
            let clip =
                std::env::temp_dir().join(format!("dial-whisper-check-{}.wav", std::process::id()));
            fs::write(&clip, silence_wav(1)).context("writing the whisper check clip")?;
            let out = probe(
                location,
                &[
                    "-m",
                    &model.to_string_lossy()[..],
                    "-f",
                    &clip.to_string_lossy()[..],
                    "-nt",
                ],
            );
            let _ = fs::remove_file(&clip);
            let text = out?;
            ensure!(
                text.lines().any(|line| !line.trim().is_empty()),
                "whisper.cpp printed no transcript for the check clip"
            );
            Ok("transcribed the check clip".into())
        }
        _ => {
            let out = probe(location, &["--version"])?;
            Ok(out.lines().next().unwrap_or("ok").to_owned())
        }
    }
}

/// Resolve standard package-manager bins absent from PATH. Executes package managers, so callers
/// must obtain installation/start authorization first.
pub(crate) fn standard_location(target: &Recipe, env: &Env) -> Result<Option<PathBuf>> {
    standard_location_with_cancel(target, env, &AtomicBool::new(false))
}

fn standard_location_with_cancel(
    target: &Recipe,
    env: &Env,
    cancel: &AtomicBool,
) -> Result<Option<PathBuf>> {
    let probe = |program: &Path, args: &[&str]| probe(program, args, cancel);
    for method in target.methods {
        let bin = match method {
            super::Method::NpmGlobal(_) => {
                let Some(npm) = env.find("npm") else { continue };
                let prefix = PathBuf::from(probe(&npm, &["prefix", "--global"])?);
                if cfg!(windows) {
                    prefix
                } else {
                    prefix.join("bin")
                }
            }
            super::Method::UvTool(_) => {
                // The uv that installs is Dial's own when none on PATH works.
                let uv = recipe("uv").and_then(|uv| locate(uv, env));
                let Some(uv) = uv.or_else(|| env.find("uv")) else {
                    continue;
                };
                PathBuf::from(probe(&uv, &["tool", "dir", "--bin"])?)
            }
            super::Method::Go(_) => {
                let Some(go) = env.find("go") else { continue };
                let gobin = probe(&go, &["env", "GOBIN"])?;
                if gobin.is_empty() {
                    let gopath = probe(&go, &["env", "GOPATH"])?;
                    std::env::split_paths(&gopath)
                        .next()
                        .context("go returned no GOPATH")?
                        .join("bin")
                } else {
                    PathBuf::from(gobin)
                }
            }
            super::Method::Rustup(_) => {
                let Some(rustup) = env.find("rustup") else {
                    continue;
                };
                // Rustup installs components into the active toolchain. Homebrew's rustup puts no
                // proxy for them on PATH, so ask rustup where the program is; `rustup which`
                // fails while the component is not installed, which means "not found" here.
                let Ok(program) = probe(&rustup, &["which", target.program]) else {
                    ensure!(!cancel.load(Ordering::Relaxed), "cancelled");
                    continue;
                };
                match Path::new(&program).parent() {
                    Some(bin) => bin.to_path_buf(),
                    None => continue,
                }
            }
            _ => continue,
        };
        anyhow::ensure!(
            bin.is_absolute(),
            "package manager returned a non-absolute bin directory: {}",
            bin.display()
        );
        let program = if cfg!(windows) {
            format!(
                "{}{}",
                target.program,
                if matches!(method, super::Method::NpmGlobal(_)) {
                    ".cmd"
                } else {
                    ".exe"
                }
            )
        } else {
            target.program.to_owned()
        };
        let path = bin.join(program);
        if crate::platform::fs::is_executable(&path) {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// Plans and runs one install, then health-checks it. Returns the healthy location.
///
/// `progress` receives every output line so a background job can show it. The caller saves
/// settings from the returned location only after this returns `Ok`.
pub fn install(
    id: &str,
    env: &Env,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf> {
    if id == "hey-dial" {
        return super::kokoro::install_keyword(&env.user_dir, cancel, progress);
    }
    if id == "kokoro" {
        return super::kokoro::install(&env.user_dir, cancel, progress);
    }
    let target: &Recipe = recipe(id).with_context(|| format!("unknown dependency {id}"))?;
    ensure!(!cancel.load(Ordering::Relaxed), "cancelled");
    if let Some(path) = super::ready_location(target, env) {
        progress(&format!("Using {} at {}", target.title, path.display()));
        return Ok(path);
    }
    let planned = plan(target, env).map_err(|blocked| anyhow::anyhow!("{blocked}"))?;
    if planned.fetch.is_some() {
        check_runtimes(id, env, cancel, progress)?;
    }
    run_plan(&planned, cancel, progress)?;
    let location = if planned.expected.as_os_str().is_empty() {
        standard_location_with_cancel(target, env, cancel)?.or_else(|| locate(target, env))
    } else {
        // On Windows npm's extensionless shim is for POSIX shells; use the .cmd beside it.
        planned.expected.is_file().then(|| {
            crate::platform::fs::executable_candidate(&planned.expected)
                .unwrap_or_else(|| planned.expected.clone())
        })
    }
    .with_context(|| format!("{} installed but no program was found", target.title))?;
    let model = (id == "whisper-cpp")
        .then(|| ensure_whisper_model(&env.user_dir, cancel, progress))
        .transpose()?;
    progress("checking that it works");
    let detail = health_with_cancel(id, &location, model.as_deref(), cancel)?;
    progress(&format!("ok: {detail}"));
    Ok(location)
}

/// Verifies the system runtimes a pinned download launches through, before downloading it.
fn check_runtimes(
    id: &str,
    env: &Env,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<()> {
    let java_home = super::plan::java_home();
    for runtime in super::download_runtimes(id) {
        let program =
            super::find_runtime(runtime, env, java_home.as_deref()).with_context(|| {
                format!("{} was not found on PATH: {}", runtime.title, runtime.hint)
            })?;
        let version = probe(&program, runtime.version_args, cancel)
            .ok()
            .and_then(|out| runtime_version(&out))
            .with_context(|| {
                format!(
                    "{} at {} did not report a version: {}",
                    runtime.title,
                    program.display(),
                    runtime.hint
                )
            })?;
        ensure!(
            version >= runtime.min,
            "{} at {} is {}.{}.{}; {}",
            runtime.title,
            program.display(),
            version.0,
            version.1,
            version.2,
            runtime.hint
        );
        progress(&format!(
            "{} found: {} {}.{}.{}",
            runtime.title,
            program.display(),
            version.0,
            version.1,
            version.2
        ));
    }
    Ok(())
}

/// The first version-like token, missing parts as zero: GA JDKs print `openjdk 21 2023-09-19`.
fn runtime_version(text: &str) -> Option<(u64, u64, u64)> {
    let token = text
        .split_whitespace()
        .find(|part| part.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = token.split('.').map(|part| {
        part.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u64>()
            .ok()
    });
    Some((
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
        parts.next().flatten().unwrap_or(0),
    ))
}

pub(crate) fn muse_host_supported() -> bool {
    match prebuilt::current_platform() {
        Some("darwin-arm64") => {
            static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *SUPPORTED.get_or_init(|| {
                probe(
                    Path::new("/usr/bin/sw_vers"),
                    &["-productVersion"],
                    &AtomicBool::new(false),
                )
                .ok()
                .and_then(|version| runtime_version(&version))
                .is_some_and(|version| version >= (26, 2, 0))
            })
        }
        // Check device visibility without running a program from PATH during discovery.
        Some("linux-x64") => {
            Path::new("/dev/nvidiactl").exists()
                && fs::read_dir("/dev").is_ok_and(|mut entries| {
                    entries.any(|entry| {
                        entry.is_ok_and(|entry| {
                            entry
                                .file_name()
                                .to_str()
                                .and_then(|name| name.strip_prefix("nvidia"))
                                .is_some_and(|index| index.parse::<u32>().is_ok())
                        })
                    })
                })
        }
        _ => false,
    }
}

/// Installs `id` after its prerequisites. Language servers use their package manager's normal
/// directories, or Dial's when only Dial's own Node.js is available; the returned path is
/// authoritative.
pub fn install_with_requirements(
    id: &str,
    env: &Env,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf> {
    let target: &Recipe = recipe(id).with_context(|| format!("unknown dependency {id}"))?;
    ensure!(!cancel.load(Ordering::Relaxed), "cancelled");
    if let Some(path) = super::ready_location(target, env) {
        return Ok(path);
    }
    super::plan::check_install(target, env).map_err(anyhow::Error::msg)?;
    for required in &super::plan::requirements(target, env) {
        let needed = recipe(required).with_context(|| format!("unknown dependency {required}"))?;
        if locate(needed, env).is_none() {
            progress(&format!("== {}", needed.title));
            // A fresh Piper setup must not depend on Homebrew or modify a system package store.
            let private_env;
            let install_env = if id == "piper" && *required == "uv" {
                private_env = Env {
                    path: Vec::new(),
                    user_dir: env.user_dir.clone(),
                };
                &private_env
            } else {
                env
            };
            install(required, install_env, cancel, progress)?;
        }
    }
    progress(&format!("== {}", target.title));
    install(id, env, cancel, progress)
}

/// Downloads the whisper.cpp model if it is missing, then checks its SHA-256. Returns its path.
/// A file that fails the checksum is deleted, never installed.
pub fn ensure_whisper_model(
    user_dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf> {
    let path = whisper_model_path(user_dir);
    if path.is_file() && sha256_file(&path)? == WHISPER_MODEL_SHA256 {
        progress("whisper model already present (sha256 ok)");
        return Ok(path);
    }
    let dir = path.parent().context("model path has no parent")?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let partial = path.with_extension("bin.part");
    progress(&format!(
        "downloading ggml-base.en.bin (about {} MB) from {WHISPER_MODEL_URL}",
        WHISPER_MODEL_BYTES / 1_000_000
    ));
    download_to(
        WHISPER_MODEL_URL,
        &partial,
        WHISPER_MODEL_BYTES,
        cancel,
        progress,
    )?;
    let got = sha256_file(&partial)?;
    if got != WHISPER_MODEL_SHA256 {
        let _ = fs::remove_file(&partial);
        bail!("whisper model checksum mismatch: expected {WHISPER_MODEL_SHA256}, got {got}");
    }
    fs::rename(&partial, &path).with_context(|| format!("saving {}", path.display()))?;
    progress("model verified (sha256 ok)");
    Ok(path)
}

pub(in crate::setup) fn download_to(
    url: &str,
    dest: &Path,
    expected: u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<()> {
    dial_core::install_tls_provider();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(DOWNLOAD_TIMEOUT))
        .build()
        .into();
    let mut response = agent
        .get(url)
        .call()
        .with_context(|| format!("GET {url}"))?;
    // ureq omits Content-Length for chunked and transparently decompressed bodies.
    // Use it only for display; it is not a trusted size pin.
    let length = response.body().content_length().filter(|&n| n > 0);
    let mut reader = response.body_mut().as_reader();
    let mut file =
        fs::File::create(dest).with_context(|| format!("creating {}", dest.display()))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    let step = if expected > 0 {
        expected / 10
    } else {
        length.map_or(10_000_000, |n| n.div_ceil(20))
    };
    let mut next_report = step;
    let mut reported = 0;
    let mut last_report = std::time::Instant::now();
    if expected == 0 {
        archive_progress(0, length, progress);
    }
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled while downloading {url}");
        }
        let n = reader
            .read(&mut buf)
            .with_context(|| format!("reading {url}"))?;
        if n == 0 {
            break;
        }
        ensure!(
            expected == 0 || total + n as u64 <= expected,
            "download exceeded its expected size: {url}"
        );
        file.write_all(&buf[..n])?;
        total += n as u64;
        if total >= next_report
            || (expected == 0 && last_report.elapsed() >= Duration::from_secs(2))
        {
            if expected > 0 {
                progress(&format!(
                    "downloaded {} of {} MB",
                    total / 1_000_000,
                    expected / 1_000_000
                ));
                next_report += step;
            } else {
                archive_progress(total, length, progress);
                next_report = total.saturating_add(step);
            }
            reported = total;
            last_report = std::time::Instant::now();
        }
    }
    crate::platform::fs::sync_file(&file)?;
    if expected == 0 && reported != total {
        archive_progress(total, length, progress);
    }
    Ok(())
}

fn archive_progress(bytes: u64, length: Option<u64>, progress: &mut dyn FnMut(&str)) {
    use dial_core::units::human_bytes;
    let received = human_bytes(bytes);
    if let Some(size) = length.filter(|&n| n > 0 && n >= bytes) {
        let percent = u128::from(bytes) * 100 / u128::from(size);
        progress(&format!(
            "Downloading: {percent}% ({received} of {})",
            human_bytes(size)
        ));
    } else {
        progress(&format!("Downloading: {received}"));
    }
}

/// Only forward complete archive counters, never arbitrary installer output, to public events.
pub fn is_archive_progress(line: &str) -> bool {
    static TRANSFER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        let size = r"[0-9]{1,8}(?:\.[0-9])? (?:B|[KMGT]iB)";
        regex::Regex::new(&format!(
            r"\ADownloading: (?:{size}|(?:[0-9]{{1,2}}|100)% \({size} of {size}\))\z"
        ))
        .unwrap()
    });
    line.starts_with("Downloading: ") && TRANSFER.is_match(line)
}

/// A mono 16 kHz 16-bit PCM WAV of silence, used as the whisper.cpp health-check clip.
fn silence_wav(seconds: u32) -> Vec<u8> {
    let data_len = 16_000 * 2 * seconds;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.resize(44 + data_len as usize, 0);
    out
}

#[cfg(test)]
mod tests;

/// Capabilities grouped by status: what is installed (with its path) and what is missing (with the
/// command that installs it on this surface: `/setup` in the TUI, `dial doctor --fix` on the
/// command line). Names are padded so the second column lines up.
pub fn list_text(env: &Env, install_command: &str) -> String {
    capability_text(env, install_command, None)
}

/// Like [`list_text`], but missing capabilities are one summary line pointing at `list_all`
/// (the full list is long and mostly irrelevant to any one project).
pub fn summary_text(env: &Env, list_all: &str) -> String {
    capability_text(env, "", Some(list_all))
}

fn capability_text(env: &Env, install_command: &str, summarize: Option<&str>) -> String {
    let rows = report(env);
    let width = rows
        .iter()
        .map(|row| row.title.chars().count())
        .max()
        .unwrap_or(0);
    let pad = |title: &str| format!("{title}{}", " ".repeat(width - title.chars().count()));
    let ready: Vec<String> = rows
        .iter()
        .filter(|row| matches!(row.status, Status::Ready))
        .map(|row| format!("  ✓ {}  {}", pad(row.title), row.detail))
        .collect();
    let missing: Vec<String> = rows
        .iter()
        .filter(|row| matches!(row.status, Status::Missing))
        .map(|row| format!("  · {}  {install_command} {}", pad(row.title), row.id))
        .collect();
    let unavailable: Vec<String> = rows
        .iter()
        .filter(|row| matches!(row.status, Status::Unavailable))
        .map(|row| format!("  – {}  {}", pad(row.title), row.detail))
        .collect();
    let mut lines = Vec::new();
    if !ready.is_empty() {
        lines.push(format!("Ready ({}):", ready.len()));
        lines.extend(ready);
    }
    if !missing.is_empty() {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        if let Some(list_all) = summarize {
            lines.push(format!(
                "Not set up: {} optional capabilit{}; `{list_all}` lists them with their setup commands.",
                missing.len(),
                if missing.len() == 1 { "y" } else { "ies" }
            ));
        } else {
            lines.push(format!(
                "Not set up ({}) — each line ends with the command that previews its setup:",
                missing.len()
            ));
            lines.extend(missing);
        }
    }
    if summarize.is_none() && !unavailable.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "Not available on this computer ({}):",
            unavailable.len()
        ));
        lines.extend(unavailable);
    }
    if lines.is_empty() {
        lines.push("No optional capabilities are known.".to_owned());
    }
    lines.join("\n")
}

/// A settings path whose program is not installed, with the setup that fixes it.
pub struct SettingOffer {
    pub path: String,
    pub id: &'static str,
    pub title: &'static str,
    pub preview: String,
}

/// Every settings path backed by a dependency that is missing right now.
pub fn setting_offers(
    env: &Env,
    tts: &TtsBackendChoice,
    stt: &SttBackendChoice,
) -> Vec<SettingOffer> {
    // The voice rows offer the program their backend would use first. On macOS `auto` speaks
    // with the built-in `say`, so nothing is offered for it.
    let tts_ids: &[&str] = match tts {
        TtsBackendChoice::Auto if cfg!(target_os = "macos") => &[],
        TtsBackendChoice::Auto => &["piper", "espeak-ng"],
        TtsBackendChoice::Piper => &["piper"],
        TtsBackendChoice::Espeak => &["espeak-ng"],
        TtsBackendChoice::Kokoro => &["kokoro"],
        TtsBackendChoice::Say | TtsBackendChoice::Openai => &[],
    };
    let stt_ids: &[&str] = match stt {
        SttBackendChoice::Auto => &["whisper-cpp", "mlx-whisper"],
        SttBackendChoice::WhisperCpp => &["whisper-cpp"],
        SttBackendChoice::MlxWhisper => &["mlx-whisper"],
        SttBackendChoice::Openai => &[],
    };
    let mut offers = Vec::new();
    for (row, ids) in [
        ("voice.tts.backend", tts_ids),
        ("voice.stt.backend", stt_ids),
    ] {
        let candidates: Vec<&Recipe> = ids.iter().filter_map(|id| recipe(id)).collect();
        // Auto and a named backend both work once any candidate is installed, so offer only when
        // none is.
        if !candidates.iter().any(|recipe| is_ready(recipe, env))
            && let Some(first) = candidates.first()
        {
            offers.push(offer(row, first, env));
        }
    }
    // Every other row names exactly one program (each LSP server).
    for recipe in super::RECIPES {
        if VOICE_RECIPES.contains(&recipe.id) {
            continue;
        }
        let settings = settings_for(recipe.id, Path::new(""));
        if settings.is_empty() || is_ready(recipe, env) {
            continue;
        }
        for (path, _) in settings {
            offers.push(offer(&path, recipe, env));
        }
    }
    offers
}

/// Recipes that voice rows reach through their backend, not through a row of their own.
const VOICE_RECIPES: &[&str] = &["piper", "espeak-ng", "kokoro", "whisper-cpp", "mlx-whisper"];

fn offer(path: &str, recipe: &Recipe, env: &Env) -> SettingOffer {
    SettingOffer {
        path: path.to_owned(),
        id: recipe.id,
        title: recipe.title,
        preview: preview_text(recipe.id, env),
    }
}

/// Exactly what `/setup <id> yes` (or `dial doctor --fix <id> --yes`) will do.
pub fn preview_text(id: &str, env: &Env) -> String {
    let Some(recipe) = recipe(id) else {
        return format!("Unknown capability `{id}`. Run /setup to list them.");
    };
    if is_ready(recipe, env) {
        return format!("{} is already set up.", recipe.title);
    }
    if let Err(blocked) = super::plan::check_install(recipe, env) {
        return blocked.to_string();
    }
    let mut lines = vec![format!("{}:", recipe.title)];
    if id == "hey-dial" {
        return super::kokoro::keyword_preview(&env.user_dir);
    }
    if id == "kokoro" {
        return super::kokoro::preview(&env.user_dir);
    }
    if id == "mlx-runtime" && cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        let dir = crate::config::paths::python_dir(&env.user_dir);
        if super::recipe("uv").is_some_and(|uv| locate(uv, env).is_none()) {
            lines.push(format!("Also sets up first: {}", preview_text("uv", env)));
        }
        lines.push("Method: uv sync --locked (Dial private Python MLX environment)".to_owned());
        lines.push("Rebuilds the private environment; restores the previous one if installation or import checks fail.".to_owned());
        lines.push(format!("Installs into: {}", dir.join(".venv").display()));
        lines.push("Confirm with: /setup mlx-runtime yes".to_owned());
        return lines.join("\n");
    }
    if id == "horizon-kv" && cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        let dir = crate::config::paths::python_dir(&env.user_dir);
        if super::recipe("uv").is_some_and(|uv| locate(uv, env).is_none()) {
            lines.push(format!("Also sets up first: {}", preview_text("uv", env)));
        }
        if super::recipe("mlx-runtime").is_some_and(|mlx| locate(mlx, env).is_none()) {
            lines.push(format!(
                "Also sets up first: {}",
                preview_text("mlx-runtime", env)
            ));
        }
        lines.push(format!(
            "Method: uv pip install {} (into Dial private Python MLX environment)",
            crate::setup::HORIZON_KV_PACKAGE
        ));
        lines.push(format!("Installs into: {}", dir.join(".venv").display()));
        lines.push("Confirm with: /setup horizon-kv yes".to_owned());
        return lines.join("\n");
    }
    for required in super::plan::unmet_requirements(recipe, env) {
        lines.push(format!(
            "Also sets up first: {}",
            preview_text(required, env)
        ));
    }
    match super::plan::preview_plan(recipe, env) {
        Ok(planned) => {
            lines.push(format!("Method: {}", planned.method));
            lines.push(format!("Installs into: {}", planned.destination.display()));
            if id == "whisper-cpp" {
                lines.push(format!(
                    "Model: ggml-base.en.bin (about {} MB) from {WHISPER_MODEL_URL} into {}, checked with sha256",
                    WHISPER_MODEL_BYTES / 1_000_000,
                    whisper_model_path(&env.user_dir).display()
                ));
            }
            if id == "espeak-ng"
                && planned.fetch.is_some()
                && let Some(note) = super::espeak::platform_note()
            {
                lines.push(note.to_owned());
            }
            if id == "ffmpeg"
                && let Some(fetch) = &planned.fetch
            {
                let project = if fetch.asset.url.contains("/BtbN/") {
                    "BtbN/FFmpeg-Builds"
                } else {
                    "ffmpeg-static"
                };
                lines.push(format!("Source: static GPL builds from the {project} project; FFmpeg itself publishes source code only."));
            }
            if let Some(fetch) = &planned.fetch {
                for fetch in std::iter::once(fetch).chain(&fetch.also) {
                    lines.push(format!(
                        "Downloads: {} (sha256 {})",
                        fetch.asset.url, fetch.asset.sha256
                    ));
                }
            }
            for step in &planned.steps {
                lines.push(format!("Runs: {}", step.display()));
            }
            lines.push(format!("Confirm with: /setup {id} yes"));
        }
        Err(blocked) => lines.push(blocked.to_string()),
    }
    lines.join("\n")
}

/// Whether an existing executable can be chosen for `id` instead of installing it.
pub fn takes_executable(id: &str) -> bool {
    crate::llm::local_format::server_variable(id).is_some()
}

/// Use an existing executable for the local model server `id` in every project, or (`None`) go back
/// to finding or installing one. The program must answer before the choice is saved.
pub fn choose_executable(env: &Env, id: &str, program: Option<&Path>) -> Result<String> {
    use crate::llm::local_format;
    let target = recipe(id).with_context(|| format!("unknown dependency {id}"))?;
    let variable = local_format::server_variable(id)
        .with_context(|| format!("{} does not take an existing executable", target.title))?;
    let Some(program) = program else {
        local_format::save_chosen_server(id, None, &env.user_dir)?;
        return Ok(match locate(target, env) {
            Some(path) => format!("{} now uses {}.", target.title, path.display()),
            None => format!("{} is no longer set to an executable.", target.title),
        });
    };
    ensure!(
        program.is_absolute(),
        "choose the executable by its full path"
    );
    let found = crate::platform::fs::executable_candidate(program)
        .with_context(|| format!("{} is not an executable file", program.display()))?;
    health(id, &found, None)
        .with_context(|| format!("{} did not answer as {}", found.display(), target.title))?;
    local_format::save_chosen_server(id, Some(&found), &env.user_dir)?;
    let mut done = format!("{} now uses {}.", target.title, found.display());
    // The variable still wins, so say so instead of reporting a choice that has no effect.
    if std::env::var_os(variable).is_some_and(|value| !value.is_empty()) {
        done.push_str(&format!(
            " {variable} is set and is used first; unset it to use this choice."
        ));
    }
    Ok(done)
}

/// Installs `id` and whatever it requires, in order. Each dependency is health-checked before
/// its settings are written, so a failed install leaves the config untouched. Returns one
/// line per dependency that was set up.
pub fn install_and_save(
    layout: &crate::config::paths::Layout,
    id: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<String>> {
    let env = Env::for_layout(layout);
    if id == "kokoro" {
        use crate::config::settings_store::{self, Scope};
        let project = settings_store::load_layer(layout, Scope::Project)?;
        // Respect an existing project override instead of saving a global setting the active chat
        // cannot see. Otherwise the one-click choice is available in every unoverridden project.
        let scope = if project
            .get("voice")
            .and_then(|v| v.get("tts"))
            .and_then(|v| v.get("backend"))
            .is_some()
        {
            Scope::Project
        } else {
            Scope::Global
        };
        let location = install(id, &env, cancel, progress)?;
        ensure!(!cancel.load(Ordering::Acquire), "Kokoro setup cancelled");
        settings_store::save_config(
            layout,
            scope,
            &[crate::config::settings_store::Change::Set {
                path: "voice.tts.backend".into(),
                value: toml::Value::String("kokoro".into()),
            }],
        )?;
        return Ok(vec![format!(
            "Kokoro selected for read-aloud: {}",
            location.display()
        )]);
    }
    let target = recipe(id).with_context(|| format!("unknown dependency {id}"))?;
    if id != "mlx-runtime"
        && let Some(path) = super::ready_location(target, &env)
    {
        return Ok(vec![format!("{}: {}", target.title, path.display())]);
    }
    super::plan::check_install(target, &env).map_err(anyhow::Error::msg)?;
    if id == "mlx-runtime" {
        let mut done = Vec::new();
        let uv_recipe = recipe("uv").expect("registered uv");
        if locate(uv_recipe, &env).is_none() {
            progress(&format!("== {}", uv_recipe.title));
            let uv_loc = install("uv", &env, cancel, progress)?;
            done.push(format!("{}: {}", uv_recipe.title, uv_loc.display()));
        }
        let emit = std::cell::RefCell::new(progress);
        crate::setup::ensure_runtime_with(layout, cancel, &|line| {
            (emit.borrow_mut())(line);
        })?;
        let progress = emit.into_inner();
        let py = crate::config::paths::python_dir(&layout.user_dir)
            .join(".venv")
            .join("bin")
            .join("python");
        progress("ok: MLX text and vision imports verified");
        done.push(format!("Local MLX runtime: {}", py.display()));
        return Ok(done);
    }
    if id == "horizon-kv" {
        let mut done = Vec::new();
        let uv_recipe = recipe("uv").expect("registered uv");
        if locate(uv_recipe, &env).is_none() {
            progress(&format!("== {}", uv_recipe.title));
            let uv_loc = install("uv", &env, cancel, progress)?;
            done.push(format!("{}: {}", uv_recipe.title, uv_loc.display()));
        }
        let mlx_recipe = recipe("mlx-runtime").expect("registered mlx-runtime");
        if locate(mlx_recipe, &env).is_none() {
            progress(&format!("== {}", mlx_recipe.title));
            let emit = std::cell::RefCell::new(&mut *progress);
            crate::setup::ensure_runtime_with(layout, cancel, &|line| {
                (emit.borrow_mut())(line);
            })?;
            let py = crate::config::paths::python_dir(&layout.user_dir)
                .join(".venv")
                .join("bin")
                .join("python");
            done.push(format!("Local MLX runtime: {}", py.display()));
        }
        progress("== HorizonKV (MLX NVMe offload)");
        {
            let emit = std::cell::RefCell::new(&mut *progress);
            crate::setup::install_horizon_kv_with(layout, cancel, &|line| {
                (emit.borrow_mut())(line);
            })?;
        }
        let py = crate::config::paths::python_dir(&layout.user_dir)
            .join(".venv")
            .join("bin")
            .join("python");
        let detail = health_with_cancel("horizon-kv", &py, None, cancel)?;
        progress(&format!("ok: {detail}"));
        done.push(format!("HorizonKV (MLX NVMe offload): {}", py.display()));
        return Ok(done);
    }
    let mut done = Vec::new();
    let mut stack = vec![id];
    let mut order = Vec::new();
    while let Some(next) = stack.pop() {
        let target = recipe(next).with_context(|| format!("unknown dependency {next}"))?;
        if order.contains(&next) || (next != id && locate(target, &env).is_some()) {
            continue;
        }
        order.push(next);
        stack.extend(super::plan::requirements(target, &env));
    }
    for next in order.into_iter().rev() {
        let target = recipe(next).expect("validated above");
        if next != id && locate(target, &env).is_some() {
            continue;
        }
        progress(&format!("== {}", target.title));
        let location = install(next, &env, cancel, progress)?;
        let mut changes: Vec<crate::config::settings_store::Change> = settings_for(next, &location)
            .into_iter()
            .map(|(path, value)| crate::config::settings_store::Change::Set {
                path,
                value: toml::Value::String(value),
            })
            .collect();
        if next == "whisper-cpp" {
            changes.push(crate::config::settings_store::Change::Set {
                path: "voice.stt.whisper_cpp_model".to_owned(),
                value: toml::Value::String(whisper_model_path(&env.user_dir).display().to_string()),
            });
        }
        if !changes.is_empty() {
            // Setup fills missing defaults, never replacing an operator's chosen
            // program or model even if it is temporarily unavailable.
            let global = crate::config::settings_store::load_layer(
                layout,
                crate::config::settings_store::Scope::Global,
            )?;
            changes.retain(|change| matches!(change, crate::config::settings_store::Change::Set { path, .. } if crate::config::schema::get(&global, path).is_none()));
        }
        if !changes.is_empty() {
            crate::config::settings_store::save_config(
                layout,
                crate::config::settings_store::Scope::Global,
                &changes,
            )?;
        }
        done.push(format!("{}: {}", target.title, location.display()));
    }
    Ok(done)
}

#[cfg(all(test, unix))]
mod fake_pm_tests;
