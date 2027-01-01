//! Owner-local persistent JavaScript/Python execution. The OS sandbox is the security boundary.
use crate::config::tools::eval::{EvalConfig, EvalLanguage};

use super::background::AdoptedJob;
use super::kernel::{
    CancelDelivery, CellAction, CellOutcome, CellRuntime, CellSpec, NativeProcess, PythonRuntime,
    code_output, require_fork_containment, resolve_operator_executable, strip_runtime_injection,
};
#[cfg(not(windows))]
use super::kernel::{fenced_command, fork_fence_prefix, shell_quote};
use crate::config::tools::kernel::KernelConfig;
use crate::config::types::Config;
use crate::tools::integrations::ext::{Tool, ToolCallback, ToolContext, ToolEvent};
use crate::tools::{ToolOutput, Workspace, tool_schema};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Component, Path};
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const DRIVER: &str = include_str!("eval/driver.cjs");
const MAX_CODE: usize = 64 * 1024;

/// Reserved callback name for `tool.batch([...])`; never a valid provider tool name. The
/// execution controller runs the entries together when all are read-only, else one at a time.
/// Controllers without batch support refuse it, and the driver then calls each entry serially.
pub const BATCH_CALLBACK: &str = "dial.batch";

pub fn callback_unavailable(name: &str) -> String {
    format!(
        "tool {name:?} is not available in this code-mode scope. Check tool.schemas for callbacks; use a direct call only if offered. Inspect prior effects before retrying."
    )
}

pub(super) mod cells;
pub(super) mod checks;
pub use checks::{check_observation, check_source_digest, is_check_source_path};
#[cfg(feature = "embedded-js")]
mod embedded;
#[cfg(feature = "embedded-js")]
pub use embedded::{WORKER_ARG as EMBEDDED_JS_WORKER_ARG, worker_main as embedded_js_worker_main};

/// Whether JavaScript cells can run without an operator-installed Node: the embedded QuickJS engine
/// is compiled in and re-executes `dial` itself.
pub const fn embedded_js_available() -> bool {
    cfg!(feature = "embedded-js")
}

/// The JavaScript kernel command: the operator's Node with the trusted driver, or (`None`) the
/// embedded engine, under the process-fork fence. The shell preserves only the trusted protocol
/// on fd 3, so native stdout/stderr cannot be interpreted as controller callbacks or result frames.
#[cfg(not(windows))]
fn js_kernel_command(workspace: &Workspace, node: Option<&Path>) -> Result<Command, String> {
    let fence = fork_fence_prefix(workspace);
    let script = match node {
        Some(node) => format!(
            "{fence} {} --no-addons -e {} 3>&1 1>&2",
            shell_quote(node.to_str().ok_or("Node executable path is not UTF-8")?),
            shell_quote(DRIVER),
        ),
        None => embedded_js_script(&fence)?,
    };
    fenced_command(workspace, &script)
}

/// Windows has no fd 3 for the protocol: it travels on stdout. The Node driver routes its own
/// stream writes to stderr; the embedded engine exposes no I/O to cells at all.
#[cfg(windows)]
fn js_kernel_command(workspace: &Workspace, node: Option<&Path>) -> Result<Command, String> {
    let (program, args) = match node {
        Some(node) => (
            node.to_str()
                .ok_or("Node executable path is not UTF-8")?
                .to_owned(),
            vec!["--no-addons".to_owned(), "-e".to_owned(), DRIVER.to_owned()],
        ),
        None => embedded_js_invocation()?,
    };
    super::kernel::windows_kernel_command(workspace, &program, &args)
}

#[cfg(all(windows, feature = "embedded-js"))]
fn embedded_js_invocation() -> Result<(String, Vec<String>), String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("locating dial for the embedded JavaScript engine: {error}"))?;
    Ok((
        exe.to_str()
            .ok_or("dial executable path is not UTF-8")?
            .to_owned(),
        vec![EMBEDDED_JS_WORKER_ARG.to_owned()],
    ))
}

#[cfg(all(windows, not(feature = "embedded-js")))]
fn embedded_js_invocation() -> Result<(String, Vec<String>), String> {
    Err("the embedded JavaScript engine is not built into this binary".into())
}

/// Shell line that serves JavaScript cells with the embedded engine: this `dial` binary re-executed
/// under the same fork fence, with the protocol pipe on fd 3.
#[cfg(all(feature = "embedded-js", not(windows)))]
fn embedded_js_script(fence: &str) -> Result<String, String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("locating dial for the embedded JavaScript engine: {error}"))?;
    let exe = exe.to_str().ok_or("dial executable path is not UTF-8")?;
    Ok(format!(
        "{fence} {} {EMBEDDED_JS_WORKER_ARG} 3>&1 1>&2",
        shell_quote(exe)
    ))
}

#[cfg(all(not(feature = "embedded-js"), not(windows)))]
fn embedded_js_script(_fence: &str) -> Result<String, String> {
    Err("the embedded JavaScript engine is not built into this binary".into())
}

/// Explicitly prepare mandatory containment for an automatic offer, without starting an interpreter.
/// Catalog/readiness queries only inspect the cached observation; they never call this hook.
pub fn prepare_containment() -> Result<(), String> {
    require_fork_containment("eval")
}

fn embedded_fallback_available(node: &str) -> bool {
    embedded_js_available() && (node != "node" || !crate::setup::deps::bundled_node::available())
}

/// `None` selects QuickJS; an unusable release payload must never silently switch engines.
fn js_launcher(workspace: &Path, node: &str) -> Result<Option<std::path::PathBuf>, String> {
    match resolve_operator_executable(workspace, node, "eval.node") {
        Ok(node) => Ok(Some(node)),
        Err(_) if embedded_fallback_available(node) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Selected languages backed by a resolved launcher or compiled engine, in preference order. Only
/// paths/build facts are inspected; version and containment preflight runs at cell launch.
pub fn installed_languages(workspace: &std::path::Path, config: &Config) -> Vec<&'static str> {
    let mut languages = Vec::new();
    let offered = config.eval.default_language.offered();
    if offered.contains(&"py")
        && super::kernel::python_launcher(workspace, &config.kernel).is_some()
    {
        languages.push("py");
    }
    if offered.contains(&"js") && js_launcher(workspace, &config.eval.node).is_ok() {
        languages.push("js");
    }
    languages
}

/// Containment is the only eval prerequisite observable without starting a cell. It does not
/// verify an operator's interpreter installation.
fn containment_readiness() -> crate::tools::surface::catalog::Readiness {
    use crate::tools::surface::catalog::Readiness;
    match super::kernel::cached_fork_containment() {
        Some(Err(reason)) => Readiness::MissingPrerequisite { reason },
        Some(Ok(())) | None => Readiness::Unknown,
    }
}

/// Interpreter prerequisites observed without starting a process. Containment and interpreter
/// versions are still checked by execution; a resolved launcher is not proof of readiness.
pub fn runtime_readiness(
    workspace: &std::path::Path,
    config: &Config,
) -> crate::tools::surface::catalog::Readiness {
    use crate::tools::surface::catalog::Readiness;
    if installed_languages(workspace, config).is_empty() {
        Readiness::MissingPrerequisite {
            reason: "No selected eval interpreter resolves. Loading eval does not install an interpreter. Status/reset/cancel remain available.".into(),
        }
    } else {
        containment_readiness()
    }
}

/// Bounded environment facts for the session prompt, using the same resolution as eval itself.
pub fn runtime_guidance(workspace: &std::path::Path, config: &Config) -> String {
    let mode = config.eval.default_language;
    let mut facts = Vec::new();
    if mode.offered().contains(&"py") {
        use super::kernel::PythonLauncher;
        facts.push(match super::kernel::python_launcher(workspace, &config.kernel) {
            Some(PythonLauncher::Bundled) => "Python resolved (language=py; bundled stdlib only; use the project's Python in shell for installed packages)",
            Some(PythonLauncher::External) => "Python resolved (language=py; prefer Python first even without shell Python; packages may differ). Prefer stdlib or installed project packages",
            None => "Python not found",
        });
    }
    if mode.offered().contains(&"js") {
        let js = match js_launcher(workspace, &config.eval.node) {
            Ok(Some(_)) => {
                "JavaScript resolved: Node (language=js; await import('node:…') or await import('pkg') from workspace root, not require)"
            }
            Ok(None) => {
                "JavaScript resolved: embedded QuickJS (language=js; not Node; only fs/path shims via require; no Buffer)"
            }
            Err(_) => "JavaScript not found",
        };
        facts.push(js);
    }
    format!(
        "- Eval launchers: {}. Default: {}. Use the target runtime for checks (not a simulation). Reuse imports. No auto-install; ask before installing dependencies.\n",
        facts.join("; "),
        mode.tag()
    )
}

pub fn tools(config: &Config) -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(EvalTool::new(
        config.eval.clone(),
        config.kernel.clone(),
    ))]
}

/// The single `eval` tool. Each cell runs in its language's persistent runtime; the namespaces are
/// independent and never share state.
struct EvalTool {
    js: JsRuntime,
    python: PythonRuntime,
}
impl EvalTool {
    fn new(js: EvalConfig, python: KernelConfig) -> Self {
        Self {
            js: JsRuntime::new(js),
            python: PythonRuntime::new(python),
        }
    }
}

/// Persistent JavaScript namespace owned by one execution owner. The shared cell lifecycle lives in
/// [`CellRuntime`]; this type supplies only the Node or embedded-engine launch.
struct JsRuntime {
    config: EvalConfig,
    cell: CellRuntime,
}
impl JsRuntime {
    fn new(config: EvalConfig) -> Self {
        Self {
            config,
            cell: CellRuntime::new(),
        }
    }
    /// Cancels the in-flight cell and reports whether one was running. JavaScript cells are killed
    /// outright rather than interrupted.
    fn cancel(&self) -> bool {
        self.cell.cancel(CancelDelivery::KillGroup)
    }
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        ctx: &ToolContext,
        action: CellAction<'_>,
        args: &Value,
        cancel: &AtomicBool,
        adopt: &dyn Fn(AdoptedJob) -> Result<String, String>,
        dispatch: &mut dyn FnMut(ToolCallback) -> ToolOutput,
        effect_started: &AtomicBool,
    ) -> Result<CellOutcome, String> {
        // Redeclaration rewriting is a pure source transform, applied before admission so that a
        // busy runtime and the namespace see the same code.
        let redeclared;
        let action = match action {
            CellAction::Eval(code) => {
                redeclared = cells::redeclarable(code);
                CellAction::Eval(&redeclared)
            }
            other => other,
        };
        let spec = CellSpec {
            code: "js",
            name: "JavaScript",
            timeout_secs: self.config.timeout_secs,
        };
        self.cell.run(
            ctx,
            spec,
            action,
            args,
            cancel,
            adopt,
            dispatch,
            effect_started,
            |slot, attempt| {
                let node = js_launcher(ctx.workspace.root(), &self.config.node)?;
                let kernel = if node.is_some() {
                    "Node kernel (install/configure eval.node)"
                } else {
                    "embedded JavaScript engine"
                };
                attempt.check()?;
                let mut command = js_kernel_command(ctx.workspace, node.as_deref())?;
                // Even the explicit filesystem-sandbox opt-out cannot inject code before the fence.
                strip_runtime_injection(&mut command);
                attempt.check()?;
                let mut process = NativeProcess::start(command, attempt.pid.clone())
                    .map_err(|error| format!("starting {kernel}: {error}"))?;
                process.backend = Some(if node.is_some() {
                    super::preludes::EvalBackend::Node
                } else {
                    super::preludes::EvalBackend::QuickJs
                });
                *slot = Some(process);
                Ok(())
            },
        )
    }
}

/// The process-fork fence, stated before the first cell so the model need not discover it by failing.
/// Shared by full and compact native offers.
pub const NO_SUBPROCESS_GUIDANCE: &str = "Cells cannot start processes (subprocess, os.system, child_process all fail); run or time programs with the shell tool.";

/// Shared by full and compact native offers.
pub const DATA_GUIDANCE: &str = "Inspect real records before computing; match fields, not mentions. Test a known case and a near miss. Check saved results independently from source, not via the same parser.";

impl Tool for EvalTool {
    fn name(&self) -> &str {
        "eval"
    }
    fn schema(&self) -> Value {
        let mode = self.js.config.default_language;
        let preference = match mode {
            EvalLanguage::Python => {
                "Default: Python 3.8+ (language=py). Calls are synchronous; never await tool.* or dial.*."
            }
            EvalLanguage::JavaScript => {
                "Default: JavaScript (language=js). Use var; await tool calls and dial I/O. Embedded JS: require fs/path only; no native addons."
            }
            EvalLanguage::Both => {
                "Default: Python 3.8+ (language=py; synchronous tool.* and dial.*, no await). JavaScript (language=js): use var; await tool calls and dial I/O. Embedded JS: require fs/path only; no native addons. Separate state."
            }
        };
        let helpers = if self.js.config.portable_helpers {
            let overwrite = match mode {
                EvalLanguage::Python => "expected_sha256=",
                EvalLanguage::JavaScript => "expectedSha256",
                EvalLanguage::Both => "Python expected_sha256=, JS expectedSha256",
            };
            format!(
                "dial.*: read/readText/readJson/readBytes(path), readLines/lines, writeText/writeJson, writeBytes (new only), run, batch (throws unless collecting), check(name,bool,optional dial.read result; local only), snapshot/fresh/restore, hex/pack/unpack. Overwrite with whole-file read hash ({overwrite}). Project-relative paths; 1 MiB/file."
            )
        } else {
            "Portable helpers are disabled.".into()
        };
        let description = format!(
            "Cells require code; language optional. {preference} {NO_SUBPROCESS_GUIDANCE} Reuse variables and results across cells. Prefer stdlib and installed packages. \
             Call only tools in tool.schemas: tool.<name>({{...}}) or tool.batch([{{name,args}},...]); denial raises ToolError. {helpers} \
             {DATA_GUIDANCE} Never retype results. Check sizes before large scans. Print summaries; output is not check evidence. Failed cells can leave changes."
        );
        tool_schema(
            "eval",
            &crate::tools::surface::catalog::execution_description("eval", &description),
            json!({
                "language":{"type":"string","enum":mode.offered(),"description":if mode == EvalLanguage::JavaScript {"Optional runtime."} else {"Windows Python needs explicit unsandboxed opt-in."}},
                "action":{"type":"string","enum":["eval","reset","cancel","status"],"description":"Default eval; reset/status/cancel need no code. Cancel without language: all runtimes."},
                "code":{"type":"string","description":"Nonblank source for eval, max 64 KiB."},
                "timeout":{"type":"integer","minimum":0,"maximum":3600,"description":"Seconds; timeout/cancel discards the namespace; callback time excluded."},
                "background":{"type":"boolean","description":"Omit: follow shell.auto_background_secs (default 0 = foreground); false: foreground; true: move now."},
                "title":{"type":"string","description":"Background job label."}
            }),
            &[],
        )
    }
    fn readiness(&self, _: &Config) -> crate::tools::surface::catalog::Readiness {
        containment_readiness()
    }
    fn needs_approval(&self, args: &Value) -> bool {
        !matches!(
            args.get("action").and_then(Value::as_str),
            Some("status" | "cancel" | "reset")
        )
    }
    fn supports_tool_dispatch(&self) -> bool {
        true
    }
    fn fork_session(&self) -> Option<Arc<dyn Tool>> {
        Some(Arc::new(Self {
            js: JsRuntime::new(self.js.config.clone()),
            python: self.python.fork(),
        }))
    }
    fn cancel_operation(&self) {
        self.js.cancel();
        self.python.cancel();
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput {
        self.call_streaming(ctx, args, &|_| {}, &AtomicBool::new(false))
    }
    fn call_streaming(
        &self,
        ctx: &ToolContext,
        args: &Value,
        on_event: &(dyn Fn(ToolEvent) + Sync),
        cancel: &AtomicBool,
    ) -> ToolOutput {
        self.call_with_dispatch(ctx, args, on_event, cancel, &no_background, &mut |_| {
            ToolOutput::err("tool callbacks require an execution controller")
        })
    }
    fn call_with_dispatch(
        &self,
        ctx: &ToolContext,
        args: &Value,
        _on_event: &(dyn Fn(ToolEvent) + Sync),
        cancel: &AtomicBool,
        adopt: &dyn Fn(AdoptedJob) -> Result<String, String>,
        dispatch: &mut dyn FnMut(ToolCallback) -> ToolOutput,
    ) -> ToolOutput {
        let started = AtomicBool::new(false);
        // Collect native facts before callback presentation/prelude conversion discards metadata.
        // Neither a cell's return value nor printed JSON can create a capture receipt.
        let mut captures = Vec::new();
        let mut files = CallbackFiles::default();
        let mut images = Vec::new();
        let mut refusal = None;
        let result =
            self.run(
                ctx,
                args,
                cancel,
                adopt,
                &mut |callback| {
                    // Callback effect defaults do not certify read-only behavior. Keep only captures
                    // from the final tool callback, rather than relabeling older pixels with the
                    // compound eval's final revision. Schema inspection cannot mutate the target.
                    if matches!(&callback, ToolCallback::Call { .. }) {
                        captures.clear();
                        images.clear();
                    }
                    let mut read = false;
                    let mut batch_reads = Vec::new();
                    if let ToolCallback::Call { name, arguments } = &callback {
                        read = name == "read";
                        if name == BATCH_CALLBACK
                            && let Some(calls) = arguments["calls"].as_array()
                        {
                            batch_reads.extend(calls.iter().enumerate().filter_map(
                                |(index, call)| (call["name"] == "read").then_some(index),
                            ));
                        }
                    }
                    let unavailable = match &callback {
                        ToolCallback::Call { name, .. } => Some(callback_unavailable(name)),
                        _ => None,
                    };
                    let output = dispatch(callback);
                    refusal = unavailable.filter(|msg| output.is_error && msg == &output.text);
                    files.observe(ctx.workspace.root(), read, &batch_reads, &output);
                    if !output.is_error && !output.execution.captures.is_empty() {
                        for image in output
                            .data
                            .as_ref()
                            .into_iter()
                            .flat_map(|data| data["images"].as_array().into_iter().flatten())
                        {
                            if let Some(reference) = image.get("reference") {
                                images.push(reference.clone());
                            }
                        }
                    }
                    captures.extend(output.execution.captures.iter().cloned());
                    output
                },
                &started,
            );
        let uncertain = result.is_err() && started.load(Ordering::Acquire);
        let mut output = match result {
            Ok(CellOutcome::Value(mut value)) => {
                // Never trust classification fields from a cell. Require the controller's
                // own refusal and an uncaught ToolError carrying that exact receipt.
                let unsupported = refusal.is_some_and(|msg| value["tool_error"]["text"] == msg);
                if let Some(data) = value.as_object_mut() {
                    data.remove("call_form");
                    data.remove("error_kind");
                    if unsupported {
                        data.insert("error_kind".into(), json!("unsupported_operation"));
                    }
                }
                if let Some(Value::String(error)) = value.get_mut("error")
                    && let Some(hint) = super::shell::scratch_write_hint(ctx.workspace.root(), error)
                {
                    error.push('\n');
                    error.push_str(hint);
                }
                code_output(Ok(value))
            },
            // Like a `bash` hand-off, a move is a launch receipt: `bg` owns the job from here and
            // reports its settlement, so the hand-off itself must not stop the turn as uncertain.
            Ok(CellOutcome::Moved(job, stall)) => {
                let mut output = ToolOutput::ok(format!(
                    "eval cell moved to the background as job {job}; this runtime stays busy until it finishes. Use `jobs` (action=output, wait, or kill) to inspect or stop it."
                ));
                if let Some(stall) = stall {
                    output.text.insert_str(0, &format!(
                        "possible stall: this cell has had {stall}, so it moved to the background still running. Host tool calls it makes from now on are refused. Find what it is waiting for, or kill it and rerun only the stuck part with a timeout.\n"
                    ));
                }
                output.data = Some(json!({"background_job": job}));
                output
            }
            Err(EvalError::Invalid(error)) => ToolOutput {
                data: Some(json!({"call_form":{"kind":"invalid_arguments","executed":false,"effects":"none"}})),
                ..ToolOutput::err(error)
            }
            .with_effects(crate::runtime::execution::Effects::None),
            Err(EvalError::Runtime(error)) => {
                let output = code_output(Err(error));
                if uncertain {
                    output.with_effects(crate::tools::surface::outcome::Effects::Unknown)
                } else {
                    output
                }
            }
        }.with_captures(captures);
        if let Some(data) = output.data.as_mut().and_then(Value::as_object_mut) {
            // Always overwrite: cell-produced fields are not host attachment provenance.
            data.remove("dial_images");
            if !images.is_empty() {
                data.insert("dial_images".into(), json!(images));
            }
        }
        files.report(&mut output);
        if !output.is_error
            && args["action"] == "reset"
            && output
                .data
                .as_ref()
                .is_some_and(|data| data["reset"] == true)
        {
            output.execution.namespace_reset = match args["language"]
                .as_str()
                .unwrap_or(ctx.config.eval.default_language.tag())
            {
                "js" => Some(crate::runtime::execution::EvalNamespace::JavaScript),
                "py" => Some(crate::runtime::execution::EvalNamespace::Python),
                _ => None,
            };
        }
        output
    }
}

/// Display summaries and separate process-local whole-read witnesses. Neither proves
/// that a cell's predicate actually used the bytes, or observes native interpreter I/O.
#[derive(Default)]
struct CallbackFiles {
    read: BTreeSet<String>,
    changed: BTreeSet<String>,
    whole: std::collections::BTreeMap<String, String>,
}

impl CallbackFiles {
    const LIMIT: usize = 64;

    fn observe(&mut self, root: &Path, read: bool, batch_reads: &[usize], output: &ToolOutput) {
        for path in &output.execution.changed_paths {
            Self::record(root, &mut self.changed, path);
        }
        if output.is_error {
            return;
        }
        let Some(data) = &output.data else { return };
        if read {
            self.record_read(root, data);
        }
        for &index in batch_reads {
            if let Some(entry) = data.get(index)
                && entry["is_error"] == false
            {
                self.record_read(root, &entry["data"]);
            }
        }
    }

    fn record_read(&mut self, root: &Path, data: &Value) {
        // Exact and paged file reads both return content and a digest.
        if data["content"].is_string()
            && data["sha256"].is_string()
            && let Some(path) = data["path"].as_str()
        {
            Self::record(root, &mut self.read, Path::new(path));
            if self.whole.len() < Self::LIMIT
                && is_check_source_path(path)
                && ["offset", "lines", "next_offset"]
                    .iter()
                    .all(|key| data.get(*key).is_none())
                && matches!(data["encoding"].as_str(), Some("text" | "base64"))
                && let Some(sha) = data["sha256"].as_str()
                && crate::storage::image_refs::is_sha256_hex(sha)
            {
                self.whole.insert(path.to_owned(), sha.to_owned());
            }
        }
    }

    fn record(root: &Path, paths: &mut BTreeSet<String>, path: &Path) {
        if paths.len() == Self::LIMIT {
            return;
        }
        let path = if path.is_absolute() {
            let Ok(path) = path.strip_prefix(root) else {
                return;
            };
            path
        } else {
            path
        };
        let Some(label) = path.to_str() else { return };
        if label.len() > 4096 || label.contains(':') || label.chars().any(char::is_control) {
            return;
        }
        let mut parts = Vec::new();
        for part in path.components() {
            match part {
                Component::Normal(name) => parts.push(name.to_str().unwrap_or_default()),
                Component::CurDir => (),
                _ => return,
            }
        }
        if !parts.is_empty() {
            paths.insert(parts.join("/"));
        }
    }

    fn report(self, output: &mut ToolOutput) {
        const KEY: &str = "dial_callback_files";
        output.execution.eval_reads = self.whole;
        let Some(data) = output.data.as_mut().and_then(Value::as_object_mut) else {
            return;
        };
        let mut changed = data.remove(KEY).is_some();
        if !self.read.is_empty() || !self.changed.is_empty() {
            let summary = |paths: BTreeSet<String>| {
                json!({
                    "count": paths.len(),
                    "capped": paths.len() == Self::LIMIT,
                    "examples": paths.into_iter().filter(|path| path.len() <= 96).take(3).collect::<Vec<_>>()
                })
            };
            data.insert(
                KEY.into(),
                json!({
                    "scope": "Workspace paths from Dial callbacks only; native I/O not tracked",
                    "read": summary(self.read),
                    "changed": summary(self.changed),
                }),
            );
            changed = true;
        }
        if changed {
            let previous_json = output.text.starts_with('{');
            let receipt = data.get(KEY).map(Value::to_string);
            if previous_json {
                output.text = Value::Object(data.clone()).to_string();
            } else if let Some(receipt) = receipt {
                output.text.push_str("\nObserved file accesses: ");
                output.text.push_str(&receipt);
            }
        }
    }
}

/// Adopter for callers without a background owner; the cell then stays in the foreground.
fn no_background(_job: AdoptedJob) -> Result<String, String> {
    Err("eval cells cannot move to the background without an execution controller".into())
}

#[derive(Debug, thiserror::Error)]
enum EvalError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Runtime(String),
}

impl EvalTool {
    fn run(
        &self,
        ctx: &ToolContext,
        args: &Value,
        cancel: &AtomicBool,
        adopt: &dyn Fn(AdoptedJob) -> Result<String, String>,
        dispatch: &mut dyn FnMut(ToolCallback) -> ToolOutput,
        effect_started: &AtomicBool,
    ) -> Result<CellOutcome, EvalError> {
        let invalid = |message: &str| EvalError::Invalid(message.to_owned());
        let action = match args.get("action") {
            None | Some(Value::Null) => "eval",
            Some(value) => value
                .as_str()
                .ok_or_else(|| invalid("action must be a string"))?,
        };

        let language = match args.get("language") {
            None => None,
            Some(Value::Null) if action == "cancel" => None,
            Some(value) => Some(
                value
                    .as_str()
                    .ok_or_else(|| invalid("language must be a string"))?,
            ),
        };
        if let Some(other) = language
            && !matches!(other, "js" | "py")
        {
            return Err(EvalError::Invalid(format!(
                "unsupported eval language {other:?}; use {}",
                ctx.config.eval.default_language.offered().join(" or ")
            )));
        }
        if action == "cancel" {
            // Without a language, cancel reaches both namespaces.
            let mut cancelled = false;
            if language != Some("py") {
                cancelled |= self.js.cancel();
            }
            if language != Some("js") {
                cancelled |= self.python.cancel();
            }
            return Ok(CellOutcome::Value(
                json!({"cancelled":cancelled,"namespace_discarded":cancelled}),
            ));
        }
        let language = language.unwrap_or(ctx.config.eval.default_language.tag());
        let action = match action {
            "status" => CellAction::Status,
            "reset" => CellAction::Reset,
            "eval" => {
                let code = args.get("code").and_then(Value::as_str);
                if code.is_some_and(|s| s.len() > MAX_CODE) {
                    return Err(EvalError::Invalid(format!(
                        "code exceeds {MAX_CODE} bytes; split the cell"
                    )));
                }
                let code = code.filter(|s| !s.trim().is_empty()).ok_or_else(|| EvalError::Invalid(format!(
                    r#"No cell ran. Send a nonblank string in the top-level code field, e.g. {{"language":"{language}","code":"1 + 1"}}. Only status, reset and cancel omit code."#
                )))?;
                validate_cell_language(language, code).map_err(|hint| {
                    match ctx.config.eval.default_language {
                        EvalLanguage::Both => invalid(hint),
                        EvalLanguage::Python => {
                            invalid("No cell ran. Use Python syntax (language=py).")
                        }
                        EvalLanguage::JavaScript => {
                            invalid("No cell ran. Use JavaScript syntax (language=js).")
                        }
                    }
                })?;
                CellAction::Eval(code)
            }
            other => {
                return Err(EvalError::Invalid(format!(
                    "unsupported eval action {other:?}; use eval, status, reset or cancel"
                )));
            }
        };
        if language == "py" {
            let mut outcome = self
                .python
                .run(ctx, action, args, cancel, adopt, dispatch, effect_started)
                .map_err(|error| EvalError::Runtime(python_unavailable_hint(error, ctx)))?;
            if let CellOutcome::Value(value) = &mut outcome
                && let Some(Value::Array(paths)) = value
                    .as_object_mut()
                    .and_then(|obj| obj.remove("_write_paths"))
                && value["error"].is_null()
            {
                crate::tools::hashline::note_eval_write_intent(ctx.workspace, &paths);
            }
            Ok(outcome)
        } else {
            self.js
                .run(ctx, action, args, cancel, adopt, dispatch, effect_started)
                .map_err(EvalError::Runtime)
        }
    }
}

/// Suggest a fallback only when offered and resolved.
fn python_unavailable_hint(error: String, ctx: &ToolContext) -> String {
    let launcher_failed = error.contains("kernel.python");
    if launcher_failed
        && ctx.config.eval.default_language == EvalLanguage::Both
        && installed_languages(ctx.workspace.root(), ctx.config).contains(&"js")
    {
        format!(
            "{error}\nJavaScript eval is available for language-independent work. It cannot verify Python-specific behavior."
        )
    } else {
        error
    }
}

// Only inspect the opening statement. Later lines may be inside a string or template.
fn validate_cell_language(language: &str, code: &str) -> Result<(), &'static str> {
    use std::sync::LazyLock;
    static PYTHON: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"^(?:import\s+\w[\w.]*(?:\s*,\s*\w|\s+as\s+|\s*[#;]|$)|from\s+[\w.]+\s+import\s+|(?:async\s+)?def\s+\w+\s*\(|class\s+\w+\s*:|(?:async\s+)?for\s+\w+(?:\s*,\s*\w+)*\s+in\s+.+:)"
        ).expect("valid Python opening statement pattern")
    });
    static JAVASCRIPT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"^(?:(?:const|let|var)\s+[\w$]+\s*=|(?:async\s+)?function\s+[\w$]+\s*\()",
        )
        .expect("valid JavaScript opening statement pattern")
    });
    let first = code
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("//"))
        .unwrap_or_default();
    if language != "py" && PYTHON.is_match(first) {
        return Err("No cell ran. Python syntax detected; retry with language=py.");
    }
    if language != "js" && JAVASCRIPT.is_match(first) {
        return Err("No cell ran. JavaScript syntax detected; retry with language=js.");
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(all(test, target_os = "linux"))]
mod linux_tests;
