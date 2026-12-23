use crate::config::types::{Config, Version};
use crate::llm::local_runtime::{GgufLoader, LocalEngine};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
#[cfg(unix)]
use std::io::Write;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MAX_OUTPUT: usize = 8 * 1024 * 1024;
const MAX_DIAGNOSTICS: usize = 256 * 1024;
#[cfg(not(test))]
const YIELD_GRACE: Duration = Duration::from_secs(2);
#[cfg(test)]
const YIELD_GRACE: Duration = Duration::from_millis(200);

struct ProcessGroup {
    child: Child,
    terminated: bool,
}

impl ProcessGroup {
    fn terminate(&mut self) {
        if !self.terminated {
            let _ = crate::platform::process::kill_group(self.child.id());
            self.terminated = true;
        }
    }

    fn exited(&self) -> io::Result<bool> {
        crate::platform::process::exited(&self.child)
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.terminate();
        let _ = self.child.wait();
    }
}

fn nonblocking(pipe: &impl crate::platform::io::Pipe) -> io::Result<()> {
    crate::platform::io::set_nonblocking(pipe)
}

// Limit work per pass so a noisy child cannot starve the deadline or stdin writer.
fn drain(
    stream: &mut (impl Read + crate::platform::io::Pipe),
    mut output: Option<&mut Vec<u8>>,
    size: &mut usize,
    limit: usize,
    name: &str,
) -> Result<bool> {
    let mut buffer = [0u8; 8192];
    for _ in 0..8 {
        match crate::platform::io::read_nonblocking(stream, &mut buffer) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                ensure!(*size + count <= limit, "{name} exceeded {limit} bytes");
                *size += count;
                if let Some(output) = output.as_mut() {
                    output.extend_from_slice(&buffer[..count]);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error).context("reading subprocess pipe"),
        }
    }
    Ok(false)
}

#[cfg(unix)]
type WorkerStdin = std::process::ChildStdin;

/// Execute an operator-approved program without a shell. The process group is
/// killed on success too, so background descendants cannot outlive the request.
/// Stderr and input are never included in errors: tools may echo private prompts.
pub fn run_command(
    program: &Path,
    args: &[String],
    input: &str,
    timeout_secs: u64,
) -> Result<String> {
    run_command_controlled(program, args, input, timeout_secs, None, None)
}

/// [`run_command`] that also stops early when `cancel` is set (the process group is killed).
pub fn run_command_cancellable(
    program: &Path,
    args: &[String],
    input: &str,
    timeout_secs: u64,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<String> {
    run_command_controlled(program, args, input, timeout_secs, Some(cancel), None)
}

#[derive(Debug, thiserror::Error)]
#[error("configured tool process ended after execution started; effects require inspection")]
pub struct ToolEffectsUnknown;

/// Configured tools share process cleanup with learning workers, but expose execution certainty.
pub fn run_tool_command(
    program: &Path,
    args: &[String],
    input: &str,
    timeout_secs: u64,
    cancel: &std::sync::atomic::AtomicBool,
    activity: Option<&crate::tools::exec::background::handoff::Activity>,
) -> Result<String> {
    ensure!(input.len() <= MAX_OUTPUT, "subprocess input exceeds 8 MiB");
    let mut command = Command::new(program);
    command
        .args(args)
        .env("DIAL_PARENT_PID", std::process::id().to_string());
    let mut policy =
        crate::runtime::process::Policy::bounded(Duration::from_secs(timeout_secs), MAX_OUTPUT);
    policy.stderr_cap = MAX_DIAGNOSTICS;
    policy.fail_on_output_limit = true;
    let output = crate::runtime::process::run_observed(
        command,
        Some(input.as_bytes().to_vec()),
        policy,
        &|| cancel.load(std::sync::atomic::Ordering::Acquire),
        &mut |pid| {
            if let Some(activity) = activity {
                activity.started(pid);
            }
        },
        &mut |_, _| {
            if let Some(activity) = activity {
                activity.output();
            }
        },
    )
    .map_err(anyhow::Error::msg)?;
    let result = if output.success() && !output.output_incomplete {
        String::from_utf8(output.stdout).context("configured subprocess output is not UTF-8")
    } else if output.cancelled {
        Err(anyhow::anyhow!("configured subprocess cancelled"))
    } else if output.timed_out {
        Err(anyhow::anyhow!(
            "configured subprocess timed out after {timeout_secs}s and was stopped; if it is slow rather than stuck, raise `timeout_secs` in its `[tools]` entry"
        ))
    } else if output.output_limited {
        Err(anyhow::anyhow!(
            "configured subprocess output exceeded its limit"
        ))
    } else {
        Err(anyhow::anyhow!(failure_message(
            output.status.and_then(|status| status.code()),
            &output.stderr
        )))
    };
    result.map_err(|error| {
        if output.started {
            error.context(ToolEffectsUnknown)
        } else {
            error
        }
    })
}

/// Most stderr bytes a configured tool's failure message repeats; the tail is kept.
const FAILURE_STDERR: usize = 4 * 1024;

/// Why a configured tool failed: its exit code and the tail of its stderr, which is where tool
/// programs (and the Python plugin SDK's `ToolError`) report the reason.
fn failure_message(code: Option<i32>, stderr: &[u8]) -> String {
    let mut message = match code {
        Some(code) => format!("configured subprocess failed (exit {code})"),
        None => "configured subprocess failed or returned incomplete output".to_owned(),
    };
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim();
    if !text.is_empty() {
        let tail = dial_core::text::tail_bytes(text, FAILURE_STDERR);
        message.push_str(": ");
        if tail.len() < text.len() {
            message.push('…');
        }
        message.push_str(tail);
    }
    message
}

fn run_command_controlled(
    program: &Path,
    args: &[String],
    input: &str,
    timeout_secs: u64,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    stop: Option<&Path>,
) -> Result<String> {
    run_command_handoff(
        program,
        args,
        input,
        ProcessControl {
            timeout_secs,
            cancel,
            stop,
            tracking: None,
        },
        &mut || Ok(()),
    )
}

/// Limits, cancellation and tracking for a worker process; shared by each handoff path.
struct ProcessControl<'a> {
    timeout_secs: u64,
    cancel: Option<&'a std::sync::atomic::AtomicBool>,
    stop: Option<&'a Path>,
    tracking: Option<&'a Config>,
}

fn run_command_handoff(
    program: &Path,
    args: &[String],
    input: &str,
    control: ProcessControl<'_>,
    on_tick: &mut dyn FnMut() -> Result<()>,
) -> Result<String> {
    let ProcessControl {
        timeout_secs,
        cancel,
        stop,
        tracking,
    } = control;
    ensure!(
        !stop.is_some_and(Path::exists),
        "improvement stopped by operator"
    );
    ensure!(input.len() <= MAX_OUTPUT, "subprocess input exceeds 8 MiB");
    let started = Instant::now();
    let timeout = Duration::from_secs(timeout_secs);
    let mut command = Command::new(program);
    command
        .args(args)
        .env("DIAL_PARENT_PID", std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = crate::platform::process::spawn_group(&mut command)
        .context("starting configured subprocess")?;
    let mut group = ProcessGroup {
        child,
        terminated: false,
    };
    let operation = serde_json::from_str::<Value>(input)
        .ok()
        .and_then(|value| value["op"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "working".into());
    let _record = tracking
        .map(|config| {
            crate::platform::process_record::Record::new(
                &config.user_dir,
                group.child.id(),
                "models",
                &config.model,
                &config.project_root,
                &config.state_dir,
                &operation,
            )
        })
        .transpose()?;
    let stdin = group
        .child
        .stdin
        .take()
        .context("missing subprocess stdin")?;
    let mut stdout = group
        .child
        .stdout
        .take()
        .context("missing subprocess stdout")?;
    let mut stderr = group
        .child
        .stderr
        .take()
        .context("missing subprocess stderr")?;
    #[cfg(unix)]
    nonblocking(&stdin).context("setting stdin nonblocking")?;
    nonblocking(&stdout).context("setting stdout nonblocking")?;
    nonblocking(&stderr).context("setting stderr nonblocking")?;
    #[cfg(unix)]
    let mut stdin: Option<WorkerStdin> = Some(stdin);
    #[cfg(windows)]
    let stdin = crate::platform::io::QueuedWriter::new(stdin, 64 * 1024);
    let mut sent = 0;
    let mut output = Vec::new();
    let mut out_size = 0;
    let mut err_size = 0;
    let mut out_done = false;
    let mut err_done = false;
    let mut status = None;
    let mut exited_at = None;
    let mut tick = crate::runtime::clock::instant_ago(Duration::from_secs(1));
    loop {
        if tick.elapsed() >= Duration::from_millis(80) {
            on_tick()?;
            tick = Instant::now();
        }
        ensure!(
            !stop.is_some_and(Path::exists),
            "improvement stopped by operator"
        );
        ensure!(
            !cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)),
            "capability verification cancelled"
        );
        ensure!(
            timeout_secs == 0 || started.elapsed() < timeout,
            "subprocess timed out after {timeout_secs}s"
        );
        #[cfg(unix)]
        if let Some(writer) = stdin.as_mut() {
            match writer.write(&input.as_bytes()[sent..]) {
                Ok(count) => sent += count,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        || error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error).context("writing subprocess input"),
            }
            if sent == input.len() {
                stdin = None;
            }
        }
        #[cfg(windows)]
        {
            if sent < input.len() {
                match stdin.try_write(&input.as_bytes()[sent..]) {
                    Ok(count) => sent += count,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            || error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error).context("writing subprocess input"),
                }
            }
            // EOF must precede child exit: the Python worker reads its request to EOF.
            // Closing only the queue lets its worker deliver accepted bytes while this
            // loop keeps draining output and checking cancellation/deadlines.
            if sent == input.len() {
                stdin.close();
            }
        }
        if !out_done {
            out_done = drain(
                &mut stdout,
                Some(&mut output),
                &mut out_size,
                MAX_OUTPUT,
                "subprocess stdout",
            )?;
        }
        if !err_done {
            err_done = drain(
                &mut stderr,
                None,
                &mut err_size,
                MAX_DIAGNOSTICS,
                "subprocess stderr",
            )?;
        }
        if status.is_none() && group.exited().context("observing subprocess exit")? {
            group.terminate();
            status = Some(group.child.wait().context("reaping subprocess")?);
            exited_at = Some(Instant::now());
        }
        if status.is_some() && out_done && err_done {
            break;
        }
        ensure!(
            !exited_at.is_some_and(|at| at.elapsed() >= Duration::from_millis(300)),
            "subprocess exited but its output pipes did not close; inherited descriptors remained open"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    #[cfg(windows)]
    {
        ensure!(
            stdin.delivered_bytes() == input.len(),
            "subprocess exited before consuming its full request"
        );
    }
    let status = status.context("subprocess has no exit status")?;
    ensure!(
        status.success(),
        "subprocess failed ({status}); {err_size} stderr bytes withheld to protect request data"
    );
    #[cfg(unix)]
    ensure!(
        sent == input.len(),
        "subprocess exited before consuming its full request"
    );
    String::from_utf8(output).context("subprocess stdout is not UTF-8")
}

pub fn call(config: &Config, request: &Value) -> Result<Value> {
    call_controlled(config, request, None)
}
pub fn call_controlled(
    config: &Config,
    request: &Value,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Value> {
    call_worker(config, request, cancel, true)
}

/// A worker call the user asked for directly (`dial weights`, `/weights`, `model_weights`). The
/// persistent `improvement.stop` switch pauses background self-improvement for a model; it does
/// not forbid inspecting or editing that model's weights, so this call ignores it. Cancellation
/// and the compute-yield rules still apply.
pub fn call_user_requested(
    config: &Config,
    request: &Value,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Value> {
    call_worker(config, request, cancel, false)
}

fn call_worker(
    config: &Config,
    request: &Value,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    honour_stop: bool,
) -> Result<Value> {
    let script = worker_script(config)?;
    let input = serde_json::to_string(request).context("serializing worker request")?;
    let worker = script.to_str().context("worker path is not UTF-8")?;
    let stop_file = config.state_dir.join("improvement.stop");
    let output = loop {
        let result = run_command_handoff(
            &config.python,
            &[worker.to_owned()],
            &input,
            ProcessControl {
                timeout_secs: config.worker_timeout_secs,
                cancel,
                stop: honour_stop.then_some(stop_file.as_path()),
                tracking: Some(config),
            },
            &mut || {
                if honour_stop {
                    super::control::check_stop(config)?;
                }
                if super::compute::background_active()
                    && (super::compute::paused(&config.user_dir)
                        || (config.compute_locks
                            && super::compute::foreground_pending(&config.user_dir)?))
                {
                    return Err(super::compute::Preempted.into());
                }
                Ok(())
            },
        );
        match result {
            Err(error) if error.downcast_ref::<super::compute::Preempted>().is_some() => {
                super::compute::Background::yield_controlled(config, cancel)?
            }
            result => break result?,
        }
    };
    let value: Value = serde_json::from_str(&output).context("worker returned invalid JSON")?;
    ensure!(value.is_object(), "worker response must be an object");
    Ok(value)
}

#[derive(Deserialize)]
struct Capabilities {
    inference: bool,
    lora: bool,
    reason: String,
    unsupported: Vec<String>,
    resolved_model: Option<PathBuf>,
}

/// Resolve which Python worker script serves `config.training.backend` (`"auto"`, `"mlx"`, or `"peft"`).
pub fn worker_script(config: &Config) -> Result<PathBuf> {
    crate::setup::refresh_worker(config)?;
    ensure!(
        config.python.is_absolute() && config.worker.is_absolute(),
        "python and worker paths must be absolute"
    );
    let use_peft = match config.training.backend.as_str() {
        "peft" => true,
        "mlx" => false,
        _ => !(cfg!(target_os = "macos") && cfg!(target_arch = "aarch64")),
    };
    if use_peft {
        let sibling = config
            .worker
            .parent()
            .context("worker path has no parent directory")?
            .join("dial_peft_worker.py");
        if sibling.is_file() {
            return Ok(sibling);
        }
    }
    Ok(config.worker.clone())
}

/// Resolve the PEFT/EXL3 worker explicitly (for CUDA EXL3 export).
fn peft_worker_script(config: &Config) -> Result<PathBuf> {
    crate::setup::refresh_worker(config)?;
    ensure!(
        config.python.is_absolute() && config.worker.is_absolute(),
        "python and worker paths must be absolute"
    );
    let sibling = config
        .worker
        .parent()
        .context("worker path has no parent directory")?
        .join("dial_peft_worker.py");
    ensure!(
        sibling.is_file(),
        "PEFT/EXL3 worker script not found at {}",
        sibling.display()
    );
    Ok(sibling)
}

/// Bump when adapter target selection or the verification contract changes.
pub fn current_lora_probe(caps: &Value) -> bool {
    caps["lora_probe_version"].as_u64() == Some(3)
}

/// Capabilities of GGUF, EXL3 and Splash models, answered without the MLX-only Python worker.
/// `None` for MLX/safetensors checkpoints and unresolved models.
fn non_mlx_capabilities(model: &str, engine: LocalEngine) -> Option<Value> {
    use crate::llm::local_format::{self, LocalFormat};
    let resolved = crate::llm::catalog::resolve_local_model(model).ok();
    let path = std::path::absolute(resolved.as_deref().unwrap_or(model)).ok()?;
    let unsupported = [
        "expert_growth",
        "routing_calibration",
        "attention_retrofit",
        "learned_step_probe",
    ];
    let (inference, reason) = match local_format::detect(&path)? {
        LocalFormat::Mlx => return None,
        LocalFormat::Gguf => {
            let result = local_format::gguf_file(&path)
                .context("GGUF weights no longer available")
                .and_then(|file| GgufLoader::resolve(&file, engine))
                .and_then(|loader| loader.program().map(|_| loader));
            match result {
                Ok(loader) => {
                    let (name, lora_note) = match loader {
                        GgufLoader::Atomic => ("Atomic Engine", " (with --lora adapter serving)"),
                        GgufLoader::LlamaCpp => ("llama.cpp", " (with --lora adapter serving)"),
                        GgufLoader::IkLlama => ("ik_llama.cpp", " (with --lora adapter serving)"),
                        GgufLoader::MistralRs => ("mistral.rs", " (fused GGUF export)"),
                    };
                    (
                        true,
                        format!(
                            "{name} is available for GGUF inference{lora_note}; run `dial improve prepare-gguf` to prepare an FP16 checkpoint for LoRA training"
                        ),
                    )
                }
                Err(error) => (false, error.to_string()),
            }
        }
        LocalFormat::Exl3 => {
            if cfg!(target_os = "macos") {
                (
                    false,
                    "EXL3 models require an NVIDIA CUDA GPU (Linux/Windows) with ExLlamaV3/TabbyAPI; use MLX or GGUF on macOS".to_owned(),
                )
            } else {
                match local_format::exl3_server() {
                    Some(_) => (
                        true,
                        "ExLlamaV3/TabbyAPI is available for EXL3 inference (with PEFT --lora-dir serving); train on an FP16/BF16 safetensors base checkpoint and export PEFT or EXL3".to_owned(),
                    ),
                    None => (
                        false,
                        "EXL3 server not found; run `/setup exl3` (or `dial doctor --fix exl3`) or set DIAL_EXL3_SERVER".to_owned(),
                    ),
                }
            }
        }
        LocalFormat::Muse => (
            local_format::muse_server().is_some(),
            "Muse Glimmer ExecuTorch exports are inference-only and require Muse Inference".to_owned(),
        ),
        LocalFormat::Splash => (
            false,
            "Splash bundles can only be run by LM Studio: select the model under the LM Studio provider".to_owned(),
        ),
    };
    Some(json!({
        "inference": inference,
        "lora": false,
        "lora_probe_version": 3,
        "reason": reason,
        "unsupported": unsupported,
        "resolved_model": path,
    }))
}

pub fn capabilities(config: &Config) -> Result<Value> {
    if let Some(result) = non_mlx_capabilities(&config.model, config.local_engine()) {
        return validate_capabilities(result);
    }
    let result = call(
        config,
        &json!({"op": "capabilities", "model": config.model}),
    )?;
    validate_capabilities(result)
}

pub fn capabilities_controlled(
    config: &Config,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Value> {
    if let Some(result) = non_mlx_capabilities(&config.model, config.local_engine()) {
        return validate_capabilities(result);
    }
    let script = worker_script(config)?;
    let input = json!({"op":"capabilities", "model":config.model}).to_string();
    let output = run_command_handoff(
        &config.python,
        &[script
            .to_str()
            .context("worker path is not UTF-8")?
            .to_owned()],
        &input,
        ProcessControl {
            timeout_secs: config.worker_timeout_secs,
            cancel: Some(cancel),
            stop: None,
            tracking: Some(config),
        },
        &mut || Ok(()),
    )?;
    validate_capabilities(serde_json::from_str(&output).context("worker returned invalid JSON")?)
}

fn validate_capabilities(result: Value) -> Result<Value> {
    let parsed: Capabilities =
        serde_json::from_value(result.clone()).context("invalid capability response")?;
    ensure!(
        !parsed.reason.trim().is_empty(),
        "worker omitted capability reason"
    );
    ensure!(
        !parsed.lora || parsed.inference,
        "LoRA capability requires inference support"
    );
    if parsed.inference {
        ensure!(
            parsed
                .resolved_model
                .as_ref()
                .is_some_and(|path| path.is_absolute() && (path.is_dir() || path.is_file())),
            "worker omitted resolved absolute model path"
        );
    }
    for feature in [
        "expert_growth",
        "routing_calibration",
        "attention_retrofit",
        "learned_step_probe",
    ] {
        ensure!(
            parsed.unsupported.iter().any(|item| item == feature),
            "worker omitted unsupported structural capability"
        );
    }
    Ok(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Generation {
    text: String,
}

pub fn generate(
    config: &Config,
    model: &str,
    adapter: Option<&Path>,
    messages: &[Value],
    temperature: f64,
    max_tokens: u32,
    seed: u64,
) -> Result<String> {
    ensure!(
        temperature.is_finite() && (0.0..=2.0).contains(&temperature),
        "temperature must be in [0, 2]"
    );
    ensure!(
        (1..=32768).contains(&max_tokens),
        "max_tokens must be in [1, 32768]"
    );
    let result = call(
        config,
        &json!({
            "op": "generate", "model": model, "adapter": adapter,
            "messages": messages, "temperature": temperature, "max_tokens": max_tokens, "seed": seed,
        }),
    )?;
    let generation: Generation =
        serde_json::from_value(result).context("invalid generation response")?;
    Ok(generation.text)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Training {
    adapter: PathBuf,
}

pub fn train(config: &Config, active: &Version, output_dir: &Path) -> Result<PathBuf> {
    ensure!(config.training.enabled, "training is disabled");
    fresh_output(output_dir)?;
    let training = &config.training;
    let mut request = json!({
        "op": "train", "model": config.model, "resume_adapter": active.adapter,
        "train_data": training.train_data, "valid_data": training.valid_data,
        "output_dir": output_dir, "iters": training.iters, "batch_size": training.batch_size,
        "grad_accumulation_steps": training.grad_accumulation_steps,
        "num_layers": training.num_layers, "rank": training.rank,
        "max_seq_length": training.max_seq_length,
        "fine_tune_type": training.fine_tune_type,
        "target_modules": training.target_modules,
        "scale": training.scale,
        "dropout": training.dropout,
        "learning_rate": training.learning_rate,
        "lr_schedule": training.lr_schedule,
        "warmup_ratio": training.warmup_ratio,
        "optimizer": training.optimizer,
        "weight_decay": training.weight_decay,
        "grad_checkpoint": training.grad_checkpoint,
        "checkpoint_every": training.checkpoint_every,
    });
    let response = if super::compute::background_active() {
        let script = worker_script(config)?;
        let control = tempfile::tempdir()?;
        let pause = control.path().join("pause");
        let progress = control.path().join("progress.json");
        request["pause_file"] = json!(pause);
        request["progress_file"] = json!(progress);
        request["resume_checkpoint"] = json!(false);
        let store = crate::storage::store::Store::open(
            &config.state_dir,
            &config.model,
            &config.use_case,
            &config.harness,
        )?;
        let started = store
            .get_meta("cycle_progress")?
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|value| value["started"].as_u64())
            .unwrap_or(super::control::now());
        let mut last_progress = String::new();
        loop {
            let input = request.to_string();
            let mut requested = None;
            let mut budget_stop = None;
            let output = run_command_handoff(
                &config.python,
                &[script
                    .to_str()
                    .context("worker path is not UTF-8")?
                    .to_owned()],
                &input,
                ProcessControl {
                    timeout_secs: config.worker_timeout_secs,
                    cancel: None,
                    stop: Some(&config.state_dir.join("improvement.stop")),
                    tracking: Some(config),
                },
                &mut || {
                    if budget_stop.is_none() {
                        match super::control::check_stop(config) {
                            Err(error)
                                if error
                                    .downcast_ref::<super::control::BudgetReached>()
                                    .is_some() =>
                            {
                                budget_stop = Some(error);
                            }
                            result => result?,
                        }
                    }
                    if budget_stop.is_some()
                        || super::compute::paused(&config.user_dir)
                        || (config.compute_locks
                            && super::compute::foreground_pending(&config.user_dir)?)
                    {
                        if !pause.exists() {
                            std::fs::write(&pause, "")?;
                        }
                        let since = requested.get_or_insert_with(Instant::now);
                        if since.elapsed() >= YIELD_GRACE {
                            if let Some(error) = budget_stop.take() {
                                return Err(error);
                            }
                            return Err(super::compute::Preempted.into());
                        }
                    }
                    if let Ok(raw) = std::fs::read_to_string(&progress)
                        && raw.len() <= 8192
                        && raw != last_progress
                    {
                        let value: Value = serde_json::from_str(&raw)?;
                        store.set_meta("training_progress", &raw)?;
                        store.set_meta("cycle_progress",&json!({"stage":value["stage"],"at":super::control::now(),"started":started,"training":value}).to_string())?;
                        last_progress = raw;
                    }
                    Ok(())
                },
            );
            // A cooperative worker may checkpoint and exit before the grace expires.
            // Budget exhaustion ends this cycle; never reacquire or retry it as preemption.
            if let Some(error) = budget_stop {
                return Err(error);
            }
            let output = match output {
                Ok(output) => output,
                Err(error) if error.downcast_ref::<super::compute::Preempted>().is_some() => {
                    // The worker is reaped before unlocking compute. Keep only the last atomically
                    // committed step; an unfinished gradient is retried after the coding turn.
                    let saved = output_dir.join("resume.json").is_file();
                    if !saved && output_dir.exists() {
                        std::fs::remove_dir_all(output_dir)?;
                    }
                    store.set_meta("lora_phase", "paused")?;
                    store.set_meta("cycle_progress",&json!({"stage":"training preempted for foreground work; waiting for idle compute","started":started,"at":super::control::now()}).to_string())?;
                    super::compute::Background::yield_to_coding(config)?;
                    if pause.exists() {
                        std::fs::remove_file(&pause)?;
                    }
                    request["resume_checkpoint"] = json!(saved);
                    store.set_meta("lora_phase", "training")?;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let value: Value =
                serde_json::from_str(&output).context("worker returned invalid training JSON")?;
            if value["paused"] != true {
                break value;
            }
            ensure!(
                output_dir.join("resume.json").is_file(),
                "paused training did not commit a checkpoint"
            );
            let checkpoint_progress = std::fs::read_to_string(&progress)
                .ok()
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
            let stage = if let Some(value) = &checkpoint_progress {
                store.set_meta("training_progress", &value.to_string())?;
                format!(
                    "training paused for coding; checkpoint saved ({} {}/{}), waiting for idle compute",
                    value["phase"].as_str().unwrap_or("step"),
                    value["iteration"],
                    value["total"]
                )
            } else {
                "training paused for coding; checkpoint saved, waiting for idle compute".into()
            };
            store.set_meta("lora_phase", "paused")?;
            store.set_meta("cycle_progress",&json!({"stage":stage,"at":super::control::now(),"started":started,"training":checkpoint_progress}).to_string())?;
            super::compute::Background::yield_to_coding(config)?;
            std::fs::remove_file(&pause)?;
            request["resume_checkpoint"] = json!(true);
            store.set_meta("lora_phase", "training")?;
            store.set_meta("cycle_progress",&json!({"stage":"resuming training from checkpoint","at":super::control::now(),"started":started}).to_string())?;
        }
    } else {
        call(config, &request)?
    };
    let trained: Training =
        serde_json::from_value(response).context("invalid training response")?;
    produced_adapter(&trained.adapter, output_dir)
}

fn fresh_output(output_dir: &Path) -> Result<()> {
    ensure!(
        output_dir.is_absolute(),
        "adapter output directory must be absolute"
    );
    ensure!(
        !output_dir.exists(),
        "adapter output directory already exists"
    );
    Ok(())
}

/// The worker must report exactly `output_dir`, holding both nonempty adapter artifacts.
fn produced_adapter(reported: &Path, output_dir: &Path) -> Result<PathBuf> {
    ensure!(
        reported.is_absolute(),
        "worker returned a relative adapter path"
    );
    let expected = output_dir
        .canonicalize()
        .context("missing adapter output directory")?;
    ensure!(
        reported == expected,
        "worker returned a different adapter directory"
    );
    let cfg_meta = std::fs::metadata(expected.join("adapter_config.json"))
        .context("missing adapter_config.json")?;
    ensure!(
        cfg_meta.is_file() && cfg_meta.len() > 0,
        "empty or invalid adapter_config.json"
    );
    let has_weights = ["adapters.safetensors", "adapter_model.safetensors"]
        .iter()
        .any(|name| {
            std::fs::metadata(expected.join(name))
                .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
        });
    ensure!(has_weights, "missing or empty adapter weights safetensors");
    Ok(expected)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Score {
    pub examples: usize,
    pub tokens: usize,
    pub mean_logprob: f64,
    /// Per-target-token mean log-probability, in file order.
    pub per_example: Vec<f64>,
    pub pair_examples: usize,
    /// Mean of logp(chosen) − logp(rejected) over preference pairs; None without pairs.
    pub pair_margin: Option<f64>,
    pub per_pair: Vec<f64>,
}

/// Teacher-forced log-probability of the verified targets in `data` under the training loss mask.
pub fn score(
    config: &Config,
    model: &str,
    adapter: Option<&Path>,
    steering: Option<(&Path, f64)>,
    data: &Path,
    max_examples: usize,
) -> Result<Score> {
    ensure!(
        (1..=256).contains(&max_examples),
        "max_examples must be in [1, 256]"
    );
    ensure!(data.is_absolute(), "scoring data path must be absolute");
    let steering = match steering {
        Some((bundle, strength)) => {
            ensure!(
                strength.is_finite() && strength > 0.0,
                "steering strength must be positive"
            );
            json!({"bundle": bundle, "strength": strength})
        }
        None => Value::Null,
    };
    let result = call(
        config,
        &json!({
            "op": "score", "model": model, "adapter": adapter, "steering": steering, "data": data,
            "max_examples": max_examples, "max_seq_length": config.training.max_seq_length,
        }),
    )?;
    let score: Score = serde_json::from_value(result).context("invalid score response")?;
    ensure!(
        (1..=max_examples).contains(&score.examples)
            && score.per_example.len() == score.examples
            && score.tokens >= score.examples
            && score.per_pair.len() == score.pair_examples
            && score.pair_margin.is_some() == (score.pair_examples > 0),
        "worker reported inconsistent score counts"
    );
    ensure!(
        score.mean_logprob.is_finite()
            && score.pair_margin.is_none_or(f64::is_finite)
            && score
                .per_example
                .iter()
                .chain(&score.per_pair)
                .all(|x| x.is_finite()),
        "worker returned a nonfinite score"
    );
    Ok(score)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Combined {
    pub output: PathBuf,
    pub rank: u32,
    pub keys: Vec<String>,
    pub num_layers: u32,
}

/// Exact weighted sum of LoRA adapters (rank concatenation), written as one resumable adapter.
pub fn adapter_combine(
    config: &Config,
    model: &str,
    inputs: &[(&Path, f64)],
    output: &Path,
) -> Result<Combined> {
    ensure!(!inputs.is_empty(), "adapter combination needs inputs");
    ensure!(
        inputs
            .iter()
            .all(|(adapter, weight)| adapter.is_absolute() && weight.is_finite()),
        "combined adapters need absolute paths and finite weights"
    );
    fresh_output(output)?;
    let inputs = inputs
        .iter()
        .map(|(adapter, weight)| json!({"adapter": adapter, "weight": weight}))
        .collect::<Vec<_>>();
    let result = call(
        config,
        &json!({"op": "adapter_combine", "model": model, "inputs": inputs, "output": output}),
    )?;
    let mut combined: Combined =
        serde_json::from_value(result).context("invalid adapter combination response")?;
    combined.output = produced_adapter(&combined.output, output)?;
    ensure!(
        combined.rank > 0 && combined.num_layers > 0 && !combined.keys.is_empty(),
        "worker returned an empty adapter combination"
    );
    Ok(combined)
}

#[derive(Debug, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fused {
    /// Standalone MLX checkpoint: the base with the adapter merged in.
    pub output: PathBuf,
    pub model_type: Option<String>,
    pub layers: u32,
    /// Full-precision weights (llama.cpp converter input) rather than the base quantization.
    pub dequantized: bool,
}

/// Merge an MLX adapter into `model`, writing a standalone checkpoint that any MLX server (Dial,
/// LM Studio, mlx_lm) loads without the adapter. `dequantize` writes full-precision weights, the
/// input llama.cpp's `convert_hf_to_gguf.py` expects; otherwise the base quantization is kept.
pub fn fuse(
    config: &Config,
    model: &str,
    adapter: &Path,
    output: &Path,
    dequantize: bool,
) -> Result<Fused> {
    let model = crate::llm::catalog::resolve_local_model(model)?;
    ensure!(
        crate::llm::local_format::detect(Path::new(&model))
            == Some(crate::llm::local_format::LocalFormat::Mlx),
        "fusing needs a local MLX base checkpoint"
    );
    ensure!(adapter.is_absolute(), "adapter path must be absolute");
    fresh_output(output)?;
    let result = call(
        config,
        &json!({"op": "fuse", "model": model, "adapter": adapter, "output": output, "dequantize": dequantize}),
    )?;
    let fused: Fused = serde_json::from_value(result).context("invalid fuse response")?;
    ensure!(
        same_dir(&fused.output, output)
            && fused.dequantized == dequantize
            && crate::llm::local_format::detect(output)
                == Some(crate::llm::local_format::LocalFormat::Mlx),
        "worker did not produce the requested checkpoint"
    );
    Ok(fused)
}

/// Export a trained adapter to standard HuggingFace PEFT format (`adapter_config.json` +
/// `adapter_model.safetensors`), compatible with ExLlamaV3/TabbyAPI, vLLM, and llama.cpp conversion.
pub fn export_peft(config: &Config, model: &str, adapter: &Path, output: &Path) -> Result<Value> {
    let model = crate::llm::catalog::resolve_local_model(model)?;
    ensure!(adapter.is_absolute(), "adapter path must be absolute");
    fresh_output(output)?;
    call(
        config,
        &json!({"op": "export_peft", "model": model, "adapter": adapter, "output": output}),
    )
}

/// Export a trained LoRA adapter to a standalone `.gguf` LoRA file for `llama-server --lora`.
/// Uses llama.cpp's `convert_lora_to_gguf.py` when present, or Dial's built-in GGUF v3 writer.
pub fn export_gguf_lora(
    config: &Config,
    model: &str,
    adapter: &Path,
    output: &Path,
    dtype: &str,
) -> Result<Value> {
    let model = crate::llm::catalog::resolve_local_model(model)?;
    ensure!(adapter.is_absolute(), "adapter path must be absolute");
    ensure!(
        output.is_absolute() && !output.exists(),
        "GGUF LoRA output path must be a new absolute file path"
    );
    let converter = crate::llm::local_format::convert_lora_to_gguf();
    call(
        config,
        &json!({
            "op": "export_gguf_lora",
            "model": model,
            "adapter": adapter,
            "output": output,
            "dtype": dtype,
            "converter_script": converter,
        }),
    )
}

/// Fuse an adapter into FP16 safetensors and convert (+ optionally quantize via `llama-quantize`)
/// into a standalone `.gguf` model file.
pub fn export_gguf(
    config: &Config,
    model: &str,
    adapter: &Path,
    output: &Path,
    quant: &str,
) -> Result<Value> {
    let model = crate::llm::catalog::resolve_local_model(model)?;
    ensure!(adapter.is_absolute(), "adapter path must be absolute");
    ensure!(
        output.is_absolute() && !output.exists(),
        "GGUF output path must be a new absolute file path"
    );
    let converter = crate::llm::local_format::convert_hf_to_gguf();
    let quantize_bin = crate::llm::local_format::llama_quantize();
    let uv_bin = crate::setup::deps::locate(
        crate::setup::deps::recipe("uv").expect("registered uv"),
        &crate::setup::deps::Env::current(&config.user_dir),
    );
    call(
        config,
        &json!({
            "op": "export_gguf",
            "model": model,
            "adapter": adapter,
            "output": output,
            "quant": quant,
            "converter_script": converter,
            "quantize_bin": quantize_bin,
            "uv_bin": uv_bin,
        }),
    )
}

/// Fuse an adapter (optional) into base safetensors and quantize to EXL3 (requires NVIDIA CUDA + exllamav3).
pub fn export_exl3(
    config: &Config,
    model: &str,
    adapter: Option<&Path>,
    output: &Path,
    bpw: f64,
) -> Result<Value> {
    let model = crate::llm::catalog::resolve_local_model(model)?;
    ensure!(
        bpw.is_finite() && (1.5..=8.0).contains(&bpw),
        "EXL3 bpw must be in [1.5, 8.0]"
    );
    if let Some(a) = adapter {
        ensure!(a.is_absolute(), "adapter path must be absolute");
    }
    fresh_output(output)?;
    let script = peft_worker_script(config)?;
    let request = json!({
        "op": "export_exl3",
        "model": model,
        "adapter": adapter,
        "output": output,
        "bpw": bpw,
    });
    let raw = run_command(
        &config.python,
        &[script
            .to_str()
            .context("PEFT worker path is not UTF-8")?
            .to_owned()],
        &request.to_string(),
        config.worker_timeout_secs,
    )?;
    let value: Value = serde_json::from_str(&raw).context("PEFT worker returned invalid JSON")?;
    ensure!(value.is_object(), "PEFT worker response must be an object");
    Ok(value)
}

/// Dequantize a local `.gguf` file into a trainable FP16 safetensors checkpoint directory.
pub fn prepare_gguf(config: &Config, source: &Path, output: &Path) -> Result<Value> {
    ensure!(source.is_absolute(), "GGUF source path must be absolute");
    fresh_output(output)?;
    let uv_bin = crate::setup::deps::locate(
        crate::setup::deps::recipe("uv").expect("registered uv"),
        &crate::setup::deps::Env::current(&config.user_dir),
    );
    call(
        config,
        &json!({
            "op": "prepare_gguf",
            "source": source,
            "output": output,
            "uv_bin": uv_bin,
        }),
    )
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Baked {
    pub output: PathBuf,
    pub layer: u32,
    pub module: String,
    pub relative_error: f64,
    pub samples: u32,
}

/// Closed-form rank-1 LoRA reproducing `strength`·vector at the bundle layer (ridge least squares
/// over attention-output inputs collected on `model`+`adapter` from prompts in `data`).
pub fn steering_bake(
    config: &Config,
    model: &str,
    adapter: Option<&Path>,
    (bundle, strength): (&Path, f64),
    data: &Path,
    ridge: f64,
    output: &Path,
) -> Result<Baked> {
    ensure!(
        strength.is_finite() && strength > 0.0,
        "steering strength must be positive"
    );
    ensure!(ridge.is_finite() && ridge > 0.0, "ridge must be positive");
    ensure!(
        bundle.is_absolute() && data.is_absolute(),
        "steering bundle and data paths must be absolute"
    );
    fresh_output(output)?;
    let result = call(
        config,
        &json!({
            "op": "steering_bake", "model": model, "adapter": adapter, "bundle": bundle,
            "strength": strength, "data": data, "ridge": ridge, "output": output,
        }),
    )?;
    let mut baked: Baked =
        serde_json::from_value(result).context("invalid steering bake response")?;
    baked.output = produced_adapter(&baked.output, output)?;
    ensure!(
        baked.samples > 0 && baked.relative_error.is_finite() && baked.relative_error >= 0.0,
        "worker returned an invalid steering bake"
    );
    Ok(baked)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sensitivity {
    layers: Vec<f64>,
    loss: f64,
    samples: u32,
}

/// Per-layer LoRA gradient-norm scores (index 0 = first layer) on up to `samples` verified examples.
pub fn sensitivity(
    config: &Config,
    model: &str,
    train_data: &Path,
    rank: u32,
    samples: u32,
    max_seq_length: u32,
) -> Result<Vec<f64>> {
    ensure!((1..=128).contains(&rank), "rank must be in [1, 128]");
    ensure!((1..=64).contains(&samples), "samples must be in [1, 64]");
    ensure!(
        (32..=8192).contains(&max_seq_length),
        "max_seq_length must be in [32, 8192]"
    );
    ensure!(
        train_data.is_absolute(),
        "training data path must be absolute"
    );
    let result = call(
        config,
        &json!({
            "op": "sensitivity", "model": model, "train_data": train_data,
            "rank": rank, "samples": samples, "max_seq_length": max_seq_length,
        }),
    )?;
    let parsed: Sensitivity =
        serde_json::from_value(result).context("invalid sensitivity response")?;
    ensure!(!parsed.layers.is_empty(), "worker returned no layer scores");
    ensure!(
        parsed
            .layers
            .iter()
            .all(|score| score.is_finite() && *score >= 0.0),
        "worker returned invalid layer scores"
    );
    ensure!(parsed.loss.is_finite(), "worker returned a nonfinite loss");
    ensure!(
        (1..=samples).contains(&parsed.samples),
        "worker reported an invalid sample count"
    );
    Ok(parsed.layers)
}

/// mlx_lm trains the last N layers: the smallest N in `[min, max]` (clamped to the layer count)
/// whose last-N suffix holds at least `coverage` of the total score mass; `min` when no usable mass.
/// Nonempty models always select at least one layer: MLX interprets a zero suffix as all layers.
pub fn choose_layers(scores: &[f64], coverage: f64, min: u32, max: u32) -> u32 {
    let count = u32::try_from(scores.len()).unwrap_or(u32::MAX);
    let upper = max.max(1).min(count);
    let lower = min.max(1).min(upper);
    let usable = |score: &f64| {
        if score.is_finite() && *score > 0.0 {
            *score
        } else {
            0.0
        }
    };
    let total: f64 = scores.iter().map(usable).sum();
    if total <= 0.0 || !total.is_finite() || coverage.is_nan() {
        return lower;
    }
    let target = coverage.clamp(0.0, 1.0) * total;
    let mut mass = 0.0;
    for (taken, score) in (1u32..).zip(scores.iter().rev().map(usable)) {
        if taken > upper {
            break;
        }
        mass += score;
        if taken >= lower && mass >= target {
            return taken;
        }
    }
    upper
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod input_tests;
