use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A fixed, focused verification command selected for changed source files.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FocusedCheck {
    pub name: String,
    pub command: String,
    pub timeout_secs: u64,
}

/// Focused checks for changed paths and the explicit gaps the selection leaves unverified.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RelatedTestPlan {
    pub checks: Vec<FocusedCheck>,
    pub limits: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Passed,
    CodeFailed,
    /// A completed nonzero exit with no affirmative source/test-defect diagnostic.
    FailedUnknownCause,
    EnvironmentUnavailable,
    PermissionDenied,
    Cancelled,
    TimedOut,
    Unverified,
}

impl CheckStatus {
    /// The process observed only an aggregate zero exit, not individual pipeline stages.
    pub(super) fn from_shell_success(command: &str) -> Self {
        if super::checks::exit_status_masked(command) {
            Self::Unverified
        } else {
            Self::Passed
        }
    }

    /// Only an observed code diagnostic may be sent to the repair loop. An unexplained nonzero
    /// exit, infrastructure, permission, cancellation, timeout or unverifiable run is not one.
    pub fn repairable(self) -> bool {
        self == CheckStatus::CodeFailed
    }

    /// Only completed, classified checks can establish a repair baseline or its passing result.
    /// Unknown runs must still reach the tracker with `None` to invalidate an earlier baseline.
    pub(in crate::agent) fn repair_exit_code(
        self,
        output: &crate::runtime::tool_output::ToolOutput,
    ) -> Option<i32> {
        let code = output.process_outcome()?.exit_code?;
        match self {
            Self::Passed if code == 0 => Some(code),
            Self::CodeFailed if code != 0 => Some(code),
            _ => None,
        }
    }
}

#[cfg(test)]
pub fn classify(
    check: &FocusedCheck,
    output: &crate::runtime::tool_output::ToolOutput,
    cancelled: bool,
) -> CheckStatus {
    classify_output(Some(check), output, cancelled)
}

/// The one verdict for a finished run, shared by cache, assistance and repair bookkeeping.
/// `check` supplies the configured runner for setup diagnosis; undeclared commands pass `None`.
/// Success requires observed process completion, not printed prose such as `[exit code: 0]`.
pub(in crate::agent) fn classify_output(
    check: Option<&FocusedCheck>,
    output: &crate::runtime::tool_output::ToolOutput,
    cancelled: bool,
) -> CheckStatus {
    classify_with_runner(check, None, output, cancelled)
}

/// Explicit configured runner facts are separate from command names and application imports.
pub(in crate::agent) fn classify_with_runner(
    check: Option<&FocusedCheck>,
    runner: Option<(&str, Option<&str>)>,
    output: &crate::runtime::tool_output::ToolOutput,
    cancelled: bool,
) -> CheckStatus {
    classify_with_artifacts(check, runner, output, cancelled, None)
}

pub(in crate::agent) fn classify_with_artifacts(
    check: Option<&FocusedCheck>,
    runner: Option<(&str, Option<&str>)>,
    output: &crate::runtime::tool_output::ToolOutput,
    cancelled: bool,
    artifacts: Option<&crate::storage::artifact::ArtifactStore>,
) -> CheckStatus {
    classify_with_reason(check, runner, output, cancelled, artifacts).0
}

/// Classify once and carry the reason for withholding verification credit alongside the verdict.
pub(super) fn classify_with_reason(
    check: Option<&FocusedCheck>,
    runner: Option<(&str, Option<&str>)>,
    output: &crate::runtime::tool_output::ToolOutput,
    cancelled: bool,
    artifacts: Option<&crate::storage::artifact::ArtifactStore>,
) -> (CheckStatus, Option<String>) {
    let unverified = |reason: &str| (CheckStatus::Unverified, Some(reason.to_owned()));
    let process = output.process_outcome();
    let status = crate::tools::ToolStatus::from_output(output);
    if cancelled
        || status == crate::tools::ToolStatus::Aborted
        || process.as_ref().is_some_and(|process| process.cancelled)
    {
        return (CheckStatus::Cancelled, None);
    }
    if status == crate::tools::ToolStatus::Timeout
        || process.as_ref().is_some_and(|process| process.timed_out)
    {
        return (CheckStatus::TimedOut, None);
    }
    if status == crate::tools::ToolStatus::Blocked {
        return (CheckStatus::PermissionDenied, None);
    }
    let Some(text) = classification_text(output, artifacts) else {
        return unverified("complete check output was not available for classification");
    };
    let incomplete = incomplete_test_reason(&text).or_else(|| {
        check
            .is_some_and(|check| unmatched_node_filter(&check.command, &text))
            .then_some("no executed test matched the name after `::`; check the test name")
    });
    let complete = process
        .as_ref()
        .is_some_and(|process| process.started && process.output_complete)
        && output.execution.effects != crate::tools::surface::outcome::Effects::Unknown;
    if complete
        && !output.is_error
        && process
            .as_ref()
            .is_some_and(|process| process.exit_code == Some(0))
        && incomplete.is_none()
    {
        if let Some(reason) =
            check.and_then(|check| super::checks::masked_check_reason(&check.command))
        {
            return unverified(reason);
        }
        return (CheckStatus::Passed, None);
    }
    let runner_launch_observed = runner.is_none()
        || (complete
            && process
                .as_ref()
                .is_some_and(|p| matches!(p.exit_code, Some(1 | 126 | 127))));
    if output.is_error
        && runner_launch_observed
        && check.is_some_and(|check| runner_problem(check, runner, &text).is_some())
    {
        return (CheckStatus::EnvironmentUnavailable, None);
    }
    let Some(process) = process.filter(|_| complete) else {
        return unverified(
            "process completion, complete output, or effect certainty was not established",
        );
    };
    if let Some(reason) = incomplete {
        return unverified(reason);
    }
    match process.exit_code {
        None => unverified("no process exit code was observed"),
        Some(0) => unverified("the execution returned a tool error despite its zero exit"),
        Some(_) if code_failure_line(&text).is_some() => (CheckStatus::CodeFailed, None),
        Some(_) => (CheckStatus::FailedUnknownCause, None),
    }
}

/// Report the observed process result separately from the controller's evidence verdict.
pub(super) fn unverified_note(
    output: &crate::runtime::tool_output::ToolOutput,
    reason: &str,
) -> String {
    if let Some(exit) = output
        .process_outcome()
        .and_then(|process| process.exit_code)
    {
        format!("Exited {exit}; no verification credit: {reason}")
    } else {
        format!("No verification credit: {reason}")
    }
}

/// Diagnostic recognition is shared with output clipping, but a useful line to retain is not
/// necessarily a code diagnosis (for example `error: network unavailable` or a warning location).
/// Require affirmative compiler, assertion, application exception or native test-runner evidence.
fn code_diagnostic_pattern() -> &'static regex::Regex {
    use regex::Regex;
    use std::sync::LazyLock;

    static CODE_DIAGNOSTIC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^\s*(fatal error|error|fatal)\[[A-Z]*\d+\]:",
            r"|^\s*(Assertion|Syntax|Indentation|Tab|Type|Name|UnboundLocal|Attribute|Index|Key|Value|ZeroDivision|Import|ModuleNotFound|Reference|Range)Error(:|$)",
            r"|^E {3}\S",
            r"|^(FAIL|ERROR): test\w*\b|^FAILED\s+\S+::\S+",
            r"|^--- FAIL:|\.\.\. FAILED$|^\s*● \S",
            r"|\bpanicked at\b",
            r"|^\s*error: (expected\b|unexpected\b|mismatched\b|cannot find\b|unresolved import\b|failed to select a version for the requirement\b)",
        ))
        .expect("code diagnostic pattern is valid")
    });
    &CODE_DIAGNOSTIC
}

pub(super) fn code_failure_line(output: &str) -> Option<usize> {
    output.lines().position(|line| {
        is_code_diagnostic(line)
            || (line.starts_with("error: no matching package named `")
                && output.contains("location searched: /"))
    })
}

fn is_code_diagnostic(line: &str) -> bool {
    inline_error().is_match(line.trim())
        || (crate::tools::code::diagnostics::is_diagnostic(line)
            && code_diagnostic_pattern().is_match(line))
        // These runner/compiler forms are not part of the clipping recognizer.
        || line.contains("assertion failed")
        || (line.contains("assertion `") && line.contains(" failed"))
        || line.starts_with("Cannot find module '")
        || go_compiler_diagnostic(line)
}

fn inline_error() -> &'static regex::Regex {
    use regex::Regex;
    use std::sync::LazyLock;
    static INLINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(.+?)(?::[0-9]+(?::[0-9]+)?|\([0-9]+,[0-9]+\)):\s*(?:fatal )?error\b")
            .expect("inline location")
    });
    &INLINE
}

/// Locate every error we can attribute, not just the first diagnostic used in repair briefs.
/// One unknown error makes the whole log ineligible. Warnings and Cargo's trailing aggregate
/// are not additional errors; an aggregate without its underlying errors is not evidence.
pub(super) fn error_paths(output: &str) -> Option<std::collections::BTreeSet<&str>> {
    use crate::tools::code::diagnostics::is_diagnostic;
    use regex::Regex;
    use std::sync::LazyLock;
    static ARROW: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^-->\s+(.+?):[0-9]+(?::[0-9]+)?$").expect("rustc location"));
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:fatal error|error|fatal)(?:\[[A-Z]*[0-9]+\])?:").expect("error header")
    });
    static SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^error: (?:could not compile `[^`]+`(?: \([^)]*\))? |aborting )due to [1-9][0-9]* previous errors?(?:; [0-9]+ warnings? emitted)?$").expect("compiler summary")
    });

    let mut paths = std::collections::BTreeSet::new();
    let mut lines = output.lines().map(str::trim);
    let mut warning = false;
    while let Some(line) = lines.next() {
        if let Some(location) = inline_error().captures(line).and_then(|m| m.get(1)) {
            paths.insert(location.as_str());
            warning = false;
        } else if SUMMARY.is_match(line) && !paths.is_empty() {
            warning = false;
        } else if HEADER.is_match(line) {
            let location = ARROW.captures(lines.next()?)?.get(1)?;
            paths.insert(location.as_str());
            warning = false;
        } else if line.starts_with("warning:") || line.starts_with("warning[") {
            warning = true;
        } else if !(warning && line.starts_with("-->"))
            && (line.starts_with("-->")
                || is_diagnostic(line)
                || is_code_diagnostic(line)
                || line.starts_with("error ")
                || line.starts_with("fatal "))
        {
            return None;
        }
    }
    (!paths.is_empty()).then_some(paths)
}

fn go_compiler_diagnostic(line: &str) -> bool {
    let Some((_, diagnostic)) = line.split_once(".go:") else {
        return false;
    };
    let Some((number, diagnostic)) = diagnostic.split_once(':') else {
        return false;
    };
    !number.is_empty()
        && number.bytes().all(|byte| byte.is_ascii_digit())
        && (diagnostic.contains("undefined:")
            || diagnostic.contains("syntax error:")
            || diagnostic.contains("cannot use ")
            || diagnostic.contains("declared and not used"))
}

/// Presentation is not exhaustive evidence. Recover complete retained bytes through the bounded
/// artifact API, never a display link or payload-supplied fact. Oversized/unavailable evidence
/// remains unverified rather than earning a pass or triggering speculative code repair.
pub(in crate::agent) fn classification_text<'a>(
    output: &'a crate::runtime::tool_output::ToolOutput,
    artifacts: Option<&crate::storage::artifact::ArtifactStore>,
) -> Option<std::borrow::Cow<'a, str>> {
    use crate::runtime::execution::Completeness;
    use std::borrow::Cow;
    let Some(integrity) = &output.execution.output else {
        // Legacy controller-created results have no presentation transform metadata.
        return Some(Cow::Borrowed(&output.text));
    };
    if integrity.capture != Completeness::Complete {
        return None;
    }
    if integrity.presentation == Completeness::Complete {
        // A failed command retains its artifact link even when all bytes fit inline, and Dial's
        // line index and project hints follow it. Cut at the link bound to this capture: output
        // can't contain its own digest, so a lookalike log line never matches.
        let text = integrity
            .artifact
            .as_ref()
            .and_then(|uri| {
                output
                    .text
                    .rsplit_once(&format!("[complete output: {uri}]\n"))
            })
            .map_or(output.text.as_str(), |(text, _)| text);
        return Some(Cow::Borrowed(text));
    }
    if integrity.retention != Completeness::Complete {
        return None;
    }
    const MAX_CLASSIFICATION_BYTES: u64 = 1024 * 1024;
    let size = integrity.original_bytes?;
    if size > MAX_CLASSIFICATION_BYTES || integrity.retained_bytes != Some(size) {
        return None;
    }
    let store = artifacts?;
    let uri = integrity.artifact.as_deref()?;
    let mut bytes = Vec::with_capacity(size as usize);
    // Even empty artifacts must be opened: metadata alone is not evidence of availability.
    loop {
        let page: serde_json::Value =
            serde_json::from_str(&store.retrieve_bytes(uri, bytes.len() as u64, 16384).ok()?)
                .ok()?;
        if page["total_bytes"].as_u64()? != size {
            return None;
        }
        use base64::Engine;
        let chunk = base64::engine::general_purpose::STANDARD
            .decode(page["data"].as_str()?)
            .ok()?;
        if chunk.len() as u64 > size.saturating_sub(bytes.len() as u64) {
            return None;
        }
        let done = bytes.len() + chunk.len() == size as usize;
        if chunk.is_empty() && !done {
            return None;
        }
        bytes.extend(chunk);
        if done {
            return String::from_utf8(bytes).ok().map(Cow::Owned);
        }
    }
}

#[cfg(test)]
mod authority_tests;

fn python_owner(root: &Path, changed: &Path) -> PathBuf {
    if changed.is_absolute()
        || changed
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return root.into();
    }
    let joined = root.join(changed);
    let mut dir = joined.parent().unwrap_or(root);
    while dir.starts_with(root) {
        if let (Ok(real), Ok(real_root)) = (dir.canonicalize(), root.canonicalize())
            && !real.starts_with(real_root)
        {
            return root.into();
        }
        if [
            "pyproject.toml",
            "setup.cfg",
            "setup.py",
            "uv.lock",
            "poetry.lock",
            "pytest.ini",
        ]
        .iter()
        .any(|name| dir.join(name).is_file())
            || venv_python(dir).is_file()
        {
            return dir.into();
        }
        if dir == root {
            break;
        }
        let Some(parent) = dir.parent() else {
            break;
        };
        dir = parent;
    }
    root.into()
}

fn venv_python(root: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        root.join(".venv/Scripts/python.exe")
    }
    #[cfg(not(windows))]
    {
        root.join(".venv/bin/python")
    }
}
fn scoped_python(root: &Path, owner: &Path, fallback: &Path, override_argv: &[String]) -> String {
    let command = if override_argv.is_empty() {
        if owner != root
            && root.join("uv.lock").is_file()
            && !owner.join("poetry.lock").is_file()
            && !venv_python(owner).is_file()
        {
            "uv run --offline --no-sync python".into()
        } else {
            python_runner(owner, fallback)
        }
    } else {
        let program = override_argv
            .first()
            .map(|arg| {
                if arg.contains(['/', '\\']) && Path::new(arg).is_relative() {
                    root.join(arg).to_string_lossy().into_owned()
                } else {
                    arg.clone()
                }
            })
            .unwrap_or_default();
        let args = override_argv
            .iter()
            .skip(1)
            .map(|arg| shell_quote(arg))
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "{}{}{}",
            shell_invocation(&program),
            if args.is_empty() { "" } else { " " },
            args
        )
    };
    if owner == root {
        command
    } else {
        #[cfg(windows)]
        {
            format!(
                "Set-Location -LiteralPath {}; if (!$?) {{ exit 1 }}; {}",
                shell_quote(&owner.to_string_lossy()),
                command
            )
        }
        #[cfg(not(windows))]
        {
            format!("cd {} && {command}", shell_quote(&owner.to_string_lossy()))
        }
    }
}

/// A shell check that failed or did not execute its tests, even if its exit was zero.
/// A user cancellation, or a run adopted into the background, settles nothing.
pub(in crate::agent) fn check_failed(output: &crate::runtime::tool_output::ToolOutput) -> bool {
    output.process_outcome().is_some_and(|process| {
        !process.cancelled
            && (process.timed_out
                || process.signal.is_some()
                || process.exit_code.is_some_and(|code| code != 0))
    }) || incomplete_test_reason(&output.text).is_some()
}

fn incomplete_test_reason(output: &str) -> Option<&'static str> {
    if zero_tests(output) {
        Some("the runner reported zero tests; check the target or test filter")
    } else if unawaited_coroutine(output) {
        Some("a test coroutine was never awaited; its assertions did not run")
    } else {
        None
    }
}

/// Python can exit zero after creating, but never running, an async test coroutine.
/// Require its located runtime diagnostic, not ordinary prose mentioning async warnings.
fn unawaited_coroutine(output: &str) -> bool {
    output.lines().any(|line| {
        let Some((location, warning)) = line.trim().split_once(": RuntimeWarning: coroutine ")
        else {
            return false;
        };
        location
            .rsplit_once(':')
            .is_some_and(|(_, number)| number.parse::<u64>().is_ok())
            && warning.starts_with('\'')
            && warning.ends_with("' was never awaited")
    })
}

/// Recognize explicit empty-suite outcomes. A successful exit alone does not prove tests executed.
/// Whole-run aggregation: a runner reports testless packages one row each (`go test` prints
/// `? pkg [no test files]`), so the run is empty only when no package executed a test.
pub(in crate::agent) fn zero_tests(output: &str) -> bool {
    if output.contains("Ran 0 tests")
        || output.contains("no tests ran")
        || output.lines().any(|line| line.trim() == "No tests found")
    {
        return true;
    }
    // Node's summary, in its spec and TAP reporters.
    let mut node_totals = output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            line.strip_prefix("ℹ tests ")
                .or_else(|| line.strip_prefix("# tests "))
                .and_then(|count| count.trim().parse::<u64>().ok())
        })
        .peekable();
    if node_totals.peek().is_some() && node_totals.all(|count| count == 0) {
        return true;
    }
    let testless = output.lines().any(|line| {
        let line = line.trim();
        line.ends_with("[no test files]") || line.ends_with("[no tests to run]")
    });
    if testless {
        let executed = output.lines().any(|line| {
            let line = line.trim();
            line.starts_with("ok ")
                && !line.ends_with("[no test files]")
                && !line.contains("[no tests to run]")
        });
        return !executed;
    }
    let mut counts = output
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix("running ")
                .and_then(|v| v.strip_suffix(" tests").or_else(|| v.strip_suffix(" test")))
                .and_then(|v| v.parse::<u64>().ok())
        })
        .peekable();
    counts.peek().is_some() && counts.all(|n| n == 0)
}

/// The start of a generated `node --test` command that runs only tests with a given name.
const NODE_FILTERED: &str = "node --test --test-name-pattern ";

/// Whether a filtered `node --test` run executed nothing. Node reports a file whose tests were all
/// filtered out as one passing test named after the file, so its summary and zero exit do not show
/// that the named test exists.
fn unmatched_node_filter(command: &str, output: &str) -> bool {
    if !command.starts_with(NODE_FILTERED) {
        return false;
    }
    let files: Vec<String> = crate::agent::safety::approval::shell_words(command)
        .unwrap_or_default()
        .iter()
        // `node --test --test-name-pattern NAME FILE...`
        .skip(4)
        .map(|file| file.replace('\\', "/"))
        .collect();
    !output.lines().any(|line| {
        let line = line.trim();
        let name = if let Some(name) = line.strip_prefix("✔ ") {
            name.rsplit_once(" (").map_or(name, |(name, _)| name)
        } else if let Some((number, name)) = line
            .strip_prefix("ok ")
            .and_then(|rest| rest.split_once(" - "))
        {
            if number.parse::<u64>().is_err() || name.contains(" # SKIP") {
                return false;
            }
            name
        } else {
            return false;
        };
        let name = name.replace('\\', "/");
        !files
            .iter()
            .any(|file| name == *file || name.ends_with(&format!("/{file}")))
    })
}

/// Select a project runner without installing packages or falling back to a different
/// interpreter when that runner fails. Commands still pass normal shell approval.
fn python_runner(root: &Path, fallback: &Path) -> String {
    if root.join("uv.lock").is_file() {
        "uv run --offline --no-sync python".into()
    } else if venv_python(root).is_file() {
        shell_invocation(&venv_python(root).to_string_lossy())
    } else if root.join("poetry.lock").is_file()
        || config_contains(root, "pyproject.toml", "[tool.poetry]")
    {
        "poetry run python".into()
    } else {
        shell_invocation(&fallback.to_string_lossy())
    }
}

/// Metadata is useful only for a simple literal launch boundary. Complex shell commands retain
/// ordinary classification rather than treating an application's missing child/import as setup.
pub(in crate::agent) fn runner_problem(
    check: &FocusedCheck,
    runner: Option<(&str, Option<&str>)>,
    output: &str,
) -> Option<&'static str> {
    let Some((program, module)) = runner else {
        return environment_problem(check, output);
    };
    let words = crate::agent::safety::approval::shell_words(&check.command)?;
    if words.first()?.as_str() != program {
        return None;
    }
    launch_problem(&words, module, output)
}

pub(super) fn launch_problem(
    words: &[String],
    module: Option<&str>,
    output: &str,
) -> Option<&'static str> {
    let program = words.first()?.as_str();
    // A launch failure has one diagnostic, not an application traceback/assertion plus a
    // missing dependency somewhere in its log. Ambiguous mixed output remains actionable.
    // The exit-code note is Dial's annotation, not program output.
    let mut diagnostics = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("[exit code: "));
    let line = diagnostics.next()?;
    if diagnostics.next().is_some() {
        return None;
    }
    let missing_module = module.is_some_and(|module| {
        words.get(1).map(String::as_str) == Some("-m")
            && words.get(2).map(String::as_str) == Some(module)
            && line
                .split_once(": No module named ")
                .is_some_and(|(executable, missing)| {
                    // Python's launch error, not a traceback's ModuleNotFoundError in application code.
                    let selected = executable == program
                        || (!program.contains(['/', '\\'])
                            && Path::new(executable).is_absolute()
                            && Path::new(executable)
                                .file_name()
                                .and_then(|name| name.to_str())
                                == Some(program));
                    selected && (missing == module || missing == format!("'{module}'"))
                })
    });
    (missing_program(line, program) || missing_module).then_some(
        "Configured verification runner unavailable (not a confirmed application failure). Restore the declared runner/environment and rerun; installation and network access still require approval.",
    )
}

fn missing_program(line: &str, program: &str) -> bool {
    line == format!("{program}: command not found")
        || line.ends_with(&format!(": {program}: command not found"))
        || line.ends_with(&format!(": {program}: not found"))
        || line == format!("env: {program}: No such file or directory")
        || line == format!("/usr/bin/env: {program}: No such file or directory")
}

/// Diagnose explicit setup failures, never reinterpret an assertion or syntax error
/// as success. Missing application modules remain code failures, not setup guesses.
pub(in crate::agent) fn environment_problem(
    check: &FocusedCheck,
    output: &str,
) -> Option<&'static str> {
    // Match the selected runner, not arbitrary missing programs invoked by application code.
    let missing_executable = |program: &str| {
        output.lines().any(|line| {
            let line = line.trim();
            missing_program(line, program)
                || line == format!("env: '{program}': No such file or directory")
        })
    };
    let cargo = (check.name == "cargo check"
        || check.name.starts_with("cargo check: ")
        || check.name.starts_with("related Rust tests:"))
        && check.command.starts_with("cargo ");
    let go = check.name.starts_with("related Go package tests:")
        && (check.command.starts_with("go test ")
            || (check.command.starts_with("cd ") && check.command.contains(" && go test ")));
    let javascript = (check.name.starts_with("related vitest test:")
        && check.command.contains("node_modules/.bin/vitest"))
        || (check.name.starts_with("related jest test:")
            && check.command.contains("node_modules/.bin/jest"));
    let offline_cache = cargo
        && check
            .command
            .split_whitespace()
            .any(|arg| arg == "--offline")
        && ((output.contains("error: no matching package named `")
            && output.contains("location searched: crates.io index")
            && output.contains("As a reminder, you're using offline mode (--offline)"))
            || (output.contains("error: failed to download `")
                && output
                    .contains("attempting to make an HTTP request, but --offline was specified")));
    if (cargo
        && (missing_executable("cargo")
            || output.contains("error: rustup could not choose a version of cargo to run, because one wasn't specified explicitly, and no default is configured.")))
        || (go && missing_executable("go"))
        || (javascript && missing_executable("node"))
        || offline_cache
    {
        return Some(
            "Verification environment unavailable (not a confirmed code failure). Restore the selected toolchain or existing offline dependency cache, then rerun this check. Installation/network setup still require approval.",
        );
    }
    if !(check.name.starts_with("python AST:") || check.name.starts_with("related Python tests:")) {
        return None;
    }
    let setup = [
        "uv: command not found",
        "poetry: command not found",
        "No module named pytest",
        "No module named 'pytest'",
        "No interpreter found",
        "does not satisfy the project's Python requirement",
        "is not allowed by the project",
    ];
    setup.iter().any(|message| output.contains(message)).then_some(
        "Verification environment unavailable or incompatible (not a confirmed code failure). Use the project's runner/interpreter and existing environment; do not edit application code to satisfy the wrong Python. Correct the environment or configure a matching verification command, then rerun this check. Packages/network setup still require approval."
    )
}

#[cfg(test)]
pub fn plan(root: &Path, python: &Path, changed_paths: &[PathBuf]) -> Vec<FocusedCheck> {
    plan_with_runner(root, python, changed_paths, &[])
}

fn cargo_manifest_check(manifest: &Path) -> FocusedCheck {
    let crate_dir = manifest.parent().unwrap_or(Path::new(""));
    FocusedCheck {
        name: format!("cargo check: {}", crate_dir.display()),
        command: format!(
            "cargo check --offline --all-targets --quiet --manifest-path {}",
            shell_quote(&manifest.to_string_lossy())
        ),
        timeout_secs: 0,
    }
}

pub fn plan_with_runner(
    root: &Path,
    python: &Path,
    changed_paths: &[PathBuf],
    override_argv: &[String],
) -> Vec<FocusedCheck> {
    let rust_paths = changed_paths
        .iter()
        .filter(|path| {
            path.extension().and_then(|extension| extension.to_str()) == Some("rs")
                || matches!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some("Cargo.toml" | "Cargo.lock")
                )
        })
        .collect::<Vec<_>>();

    let mut checks = Vec::new();
    let root_manifest = root.join("Cargo.toml").is_file();
    let workspace = config_contains(root, "Cargo.toml", "[workspace]");
    // Manifest/lock/shared root changes can affect dependents beyond a file's owning package.
    let broaden = root_manifest
        && rust_paths.iter().any(|path| {
            matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some("Cargo.toml" | "Cargo.lock")
            ) || cargo_owner(root, path).is_none()
        });
    if !rust_paths.is_empty() && broaden {
        checks.push(FocusedCheck {
            name: "cargo check".to_owned(),
            command: format!(
                "cargo check --offline --all-targets --quiet{}",
                if workspace { " --workspace" } else { "" }
            ),
            timeout_secs: 0,
        });
    } else {
        let mut owners = Vec::new();
        for path in rust_paths {
            if let Some(manifest) = cargo_owner(root, path)
                && !owners.contains(&manifest)
            {
                owners.push(manifest);
            }
        }
        checks.extend(owners.iter().map(|manifest| cargo_manifest_check(manifest)));
    }

    // Parse changed scripts before compiling crates, without reordering configured checks.
    let cargo_count = checks.len();
    let mut seen_python_paths = HashSet::new();
    for path in changed_paths {
        if path.extension().and_then(|extension| extension.to_str()) != Some("py")
            || !seen_python_paths.insert(path)
        {
            continue;
        }
        // A renamed or deleted file has no post-change content to parse, so it gets no syntax obligation.
        // Only a confirmed absence counts: an unreadable path keeps its check so the failure stays explicit.
        if removed_from(root, path) {
            continue;
        }

        let owner = python_owner(root, path);
        let relative = root
            .join(path)
            .strip_prefix(&owner)
            .unwrap_or(path)
            .to_path_buf();
        let path = path.to_string_lossy();
        let python_code = "import ast, pathlib, sys; p = sys.argv[1]; ast.parse(pathlib.Path(p).read_text(encoding='utf-8'), filename=p)";
        checks.push(FocusedCheck {
            name: format!("python AST: {path}"),
            command: [
                scoped_python(root, &owner, python, override_argv),
                shell_quote("-I"),
                shell_quote("-S"),
                // Cold stdlib imports must not mutate the runtime identity around this check.
                shell_quote("-B"),
                shell_quote("-c"),
                shell_quote(python_code),
                shell_quote(&relative.to_string_lossy()),
            ]
            .join(" "),
            timeout_secs: 0,
        });
    }

    checks.rotate_left(cargo_count);
    checks
}

/// Only the exact generated isolated AST command has automatically known project inputs.
/// Runner wrappers can read arbitrary configuration or execute hooks, so never infer their inputs.
pub(in crate::agent) fn automatic_python_source(
    root: &Path,
    python: &Path,
    override_argv: &[String],
    check: &FocusedCheck,
) -> Option<PathBuf> {
    if !override_argv.is_empty() {
        return None;
    }
    let source = PathBuf::from(check.name.strip_prefix("python AST: ")?);
    if source
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let owner = python_owner(root, &source);
    if scoped_python(root, &owner, python, &[])
        != scoped_python(
            root,
            &owner,
            python,
            &[python.to_string_lossy().into_owned()],
        )
    {
        return None;
    }
    let generated = plan_with_runner(root, python, std::slice::from_ref(&source), &[]);
    (generated.as_slice() == std::slice::from_ref(check)).then_some(source)
}

/// Whether `path` is confirmed absent from the post-change workspace (renamed away or deleted).
/// Any other lookup failure, such as a permission error, is not absence and keeps its obligation.
fn removed_from(root: &Path, path: &Path) -> bool {
    matches!(
        std::fs::symlink_metadata(root.join(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

/// Whether an automatically planned Python AST check would launch the bare fallback interpreter
/// although that interpreter resolves neither as a path nor on `PATH`. Such a check can only fail
/// with "command not found", which the verify report then lists as an unexplained failure of the
/// model's file (a leftover helper in an image without Python). Project runners (uv, a virtualenv,
/// Poetry) and an operator `python_command` keep their checks, so a broken project setup still
/// surfaces.
pub(in crate::agent) fn python_ast_unrunnable(
    root: &Path,
    python: &Path,
    override_argv: &[String],
    check: &FocusedCheck,
) -> bool {
    // Windows resolution needs PATHEXT; keep the check rather than guess absence there.
    if cfg!(windows) || !override_argv.is_empty() {
        return false;
    }
    let Some(source) = check.name.strip_prefix("python AST: ") else {
        return false;
    };
    let owner = python_owner(root, Path::new(source));
    let root_uv = owner != root
        && root.join("uv.lock").is_file()
        && !owner.join("poetry.lock").is_file()
        && !venv_python(&owner).is_file();
    if root_uv || python_runner(&owner, python) != shell_invocation(&python.to_string_lossy()) {
        return false;
    }
    if python.components().count() > 1 {
        !python.is_file()
    } else {
        !crate::tools::integrations::mcp::catalog::on_path(&python.to_string_lossy())
    }
}

/// A retained Python AST obligation whose file is gone is obsolete: nothing remains to parse.
pub fn obsolete_check(root: &Path, check: &FocusedCheck) -> bool {
    check
        .name
        .strip_prefix("python AST: ")
        .is_some_and(|path| removed_from(root, Path::new(path)))
}

/// Workspace-relative manifest of the nearest crate below `root` that owns `changed`.
fn cargo_owner(root: &Path, changed: &Path) -> Option<PathBuf> {
    if changed.is_absolute()
        || changed
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let mut dir = changed.parent();
    while let Some(current) = dir {
        if current.as_os_str().is_empty() {
            return None;
        }
        let manifest = current.join("Cargo.toml");
        if root.join(&manifest).is_file() {
            return Some(manifest);
        }
        dir = current.parent();
    }
    None
}

/// Verification boundary inferred from the same metadata the check planner uses.
/// This does not resolve a language symbol or establish which tests cover the path.
pub(super) fn check_path_boundary(root: &Path, path: &Path) -> Option<(&'static str, PathBuf)> {
    if path.is_absolute()
        || path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    match path.extension()?.to_str()? {
        "rs" => cargo_owner(root, path)
            .or_else(|| {
                root.join("Cargo.toml")
                    .is_file()
                    .then(|| PathBuf::from("Cargo.toml"))
            })
            .map(|manifest| ("cargo_manifest_boundary", manifest)),
        "py" => {
            let owner = python_owner(root, path);
            let relative = owner.strip_prefix(root).ok()?;
            Some((
                if relative.as_os_str().is_empty() {
                    "python_workspace_boundary"
                } else {
                    "python_metadata_boundary"
                },
                if relative.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    relative.to_path_buf()
                },
            ))
        }
        _ => None,
    }
}

/// Changed paths beyond this count are not mapped to related tests.
pub const RELATED_TEST_PATH_LIMIT: usize = 32;

/// Explicit gaps in automatic test selection, so a passing run is not read as full coverage.
/// Path-only gaps here; root-aware gaps come from `related_test_plan_with_runner`.
pub fn coverage_limits(changed: &[PathBuf]) -> Vec<String> {
    let mut limits = Vec::new();
    if changed.len() > RELATED_TEST_PATH_LIMIT {
        limits.push(format!(
            "related-test selection covered the first {RELATED_TEST_PATH_LIMIT} of {} changed paths; run broader tests for the rest",
            changed.len()
        ));
    }
    limits.extend(changed.iter().filter_map(|path| static_gap(path)));
    limits
}

fn config_contains(root: &Path, file: &str, marker: &str) -> bool {
    let path = root.join(file);
    std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() <= 1024 * 1024)
        && std::fs::read_to_string(path).is_ok_and(|text| text.contains(marker))
}

fn pytest_configured(root: &Path) -> bool {
    root.join("pytest.ini").is_file()
        || config_contains(root, "pyproject.toml", "[tool.pytest.")
        || config_contains(root, "setup.cfg", "[tool:pytest]")
}

/// Outcome of mapping one changed Rust path to Cargo tests.
enum RustSelection {
    Check {
        check: FocusedCheck,
        target: PathBuf,
        filter: String,
    },
    /// A gap the caller reports; the path gets compile coverage only.
    Gap(String),
    /// Already reported by `coverage_limits` from the path alone.
    Static,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RustKind {
    Lib,
    Bin,
    Test,
    Example,
}

/// One Cargo target of a package. `root` is workspace-relative. `module_dir` is the directory whose
/// files belong to the target's module tree; `None` for a file-form root that owns only itself.
struct RustTarget {
    kind: RustKind,
    name: String,
    root: PathBuf,
    module_dir: Option<PathBuf>,
}

struct RustPackage {
    dir: PathBuf,
    /// A workspace-root manifest otherwise selects its default members, not this package.
    workspace_package: Option<String>,
    targets: Vec<RustTarget>,
}

fn normalize(path: &Path) -> PathBuf {
    path.components()
        .filter(|part| !matches!(part, std::path::Component::CurDir))
        .collect()
}

fn read_manifest(root: &Path, manifest: &Path) -> Option<toml::Table> {
    let path = root.join(manifest);
    if std::fs::metadata(&path).ok()?.len() > 1024 * 1024 {
        return None;
    }
    toml::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn target_at(kind: RustKind, name: String, dir: &Path, rel: &str) -> RustTarget {
    let root = normalize(&dir.join(rel));
    let crate_root = matches!(
        root.file_stem().and_then(|s| s.to_str()),
        Some("lib" | "main")
    );
    let module_dir = crate_root.then(|| root.parent().unwrap_or(Path::new("")).to_path_buf());
    RustTarget {
        kind,
        name,
        root,
        module_dir,
    }
}

fn push_target(targets: &mut Vec<RustTarget>, target: RustTarget) {
    if !targets.iter().any(|existing| existing.root == target.root) {
        targets.push(target);
    }
}

/// Cargo auto-discovers `<sub>/*.rs` and `<sub>/*/main.rs` unless the manifest disables it.
fn discover_targets(
    root: &Path,
    dir: &Path,
    sub: &str,
    kind: RustKind,
    targets: &mut Vec<RustTarget>,
) {
    let base = root.join(dir).join(sub);
    let Ok(entries) = std::fs::read_dir(&base) else {
        return;
    };
    let mut found: Vec<(String, String)> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let (Ok(name), Ok(file_type)) = (entry.file_name().into_string(), entry.file_type()) else {
            continue;
        };
        if file_type.is_file() {
            if let Some(stem) = name.strip_suffix(".rs") {
                found.push((stem.to_owned(), format!("{sub}/{name}")));
            }
        } else if file_type.is_dir() && base.join(&name).join("main.rs").is_file() {
            found.push((name.clone(), format!("{sub}/{name}/main.rs")));
        }
    }
    found.sort();
    for (name, rel) in found {
        push_target(targets, target_at(kind, name, dir, &rel));
    }
}

/// `(name, path)` of each `[[key]]` table in the manifest.
fn declared_targets(manifest: &toml::Table, key: &str) -> Vec<(Option<String>, Option<String>)> {
    manifest
        .get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
        .map(|table| {
            let text = |field: &str| {
                table
                    .get(field)
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned)
            };
            (text("name"), text("path"))
        })
        .collect()
}

/// Reads a package's Cargo targets from its manifest. `None` for a virtual or unreadable manifest.
fn load_package(root: &Path, dir: &Path) -> Option<RustPackage> {
    let manifest = read_manifest(root, &dir.join("Cargo.toml"))?;
    let package = manifest.get("package")?.as_table()?;
    let name = package.get("name")?.as_str()?.to_owned();
    let auto = |key: &str| {
        package
            .get(key)
            .and_then(toml::Value::as_bool)
            .unwrap_or(true)
    };
    let base = root.join(dir);
    let mut targets = Vec::new();

    let lib = manifest.get("lib").and_then(toml::Value::as_table);
    let lib_field = |field: &str| {
        lib.and_then(|table| table.get(field))
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
    };
    if let Some(rel) = lib_field("path").or_else(|| {
        base.join("src/lib.rs")
            .is_file()
            .then(|| "src/lib.rs".to_owned())
    }) {
        let lib_name = lib_field("name").unwrap_or_else(|| name.replace('-', "_"));
        push_target(&mut targets, target_at(RustKind::Lib, lib_name, dir, &rel));
    }

    // Declared targets come first so their paths win over discovered duplicates.
    for (bin, path) in declared_targets(&manifest, "bin") {
        let Some(bin) = bin else {
            continue;
        };
        let rel = path.unwrap_or_else(|| format!("src/bin/{bin}.rs"));
        push_target(&mut targets, target_at(RustKind::Bin, bin, dir, &rel));
    }
    if auto("autobins") {
        if base.join("src/main.rs").is_file() {
            push_target(
                &mut targets,
                target_at(RustKind::Bin, name.clone(), dir, "src/main.rs"),
            );
        }
        discover_targets(root, dir, "src/bin", RustKind::Bin, &mut targets);
    }
    for (test, path) in declared_targets(&manifest, "test") {
        let Some(test) = test else {
            continue;
        };
        let rel = path.unwrap_or_else(|| format!("tests/{test}.rs"));
        push_target(&mut targets, target_at(RustKind::Test, test, dir, &rel));
    }
    if auto("autotests") {
        discover_targets(root, dir, "tests", RustKind::Test, &mut targets);
    }
    for (example, path) in declared_targets(&manifest, "example") {
        let Some(example) = example else {
            continue;
        };
        let rel = path.unwrap_or_else(|| format!("examples/{example}.rs"));
        push_target(
            &mut targets,
            target_at(RustKind::Example, example, dir, &rel),
        );
    }
    if auto("autoexamples") {
        discover_targets(root, dir, "examples", RustKind::Example, &mut targets);
    }
    Some(RustPackage {
        dir: dir.to_path_buf(),
        workspace_package: manifest.contains_key("workspace").then_some(name),
        targets,
    })
}

/// The nearest manifest at or above the file's directory must be a readable package.
fn owning_package<'a>(
    root: &Path,
    file: &Path,
    packages: &'a mut HashMap<PathBuf, Option<RustPackage>>,
) -> Result<&'a RustPackage, &'static str> {
    let mut dir = file.parent().map(normalize).unwrap_or_default();
    loop {
        if root.join(&dir).join("Cargo.toml").is_file() {
            return packages
                .entry(dir)
                .or_insert_with_key(|dir| load_package(root, dir))
                .as_ref()
                .ok_or("manifest is unreadable or not a package");
        }
        if dir.as_os_str().is_empty() {
            return Err("no owning Cargo package");
        }
        dir = dir.parent().map(Path::to_path_buf).unwrap_or_default();
    }
}

/// Deepest directory-owning target containing `file`. Same-directory crate roots must declare
/// its top-level module; the library wins only when both roots actually share that module.
fn owning_target<'a>(
    root: &Path,
    package: &'a RustPackage,
    file: &Path,
) -> Option<(&'a RustTarget, &'a Path)> {
    let candidates: Vec<_> = package
        .targets
        .iter()
        .filter_map(|target| {
            let dir = target.module_dir.as_deref()?;
            (!dir.as_os_str().is_empty() && file.starts_with(dir)).then_some((target, dir))
        })
        .collect();
    let depth = candidates
        .iter()
        .map(|(_, dir)| dir.components().count())
        .max()?;
    let mut deepest = candidates
        .into_iter()
        .filter(|(_, dir)| dir.components().count() == depth);
    let first = deepest.next()?;
    let rest: Vec<_> = deepest.collect();
    if rest.is_empty() {
        return Some(first);
    }
    std::iter::once(first).chain(rest).find(|(target, dir)| {
        let Some(component) = file
            .strip_prefix(dir)
            .ok()
            .and_then(|rel| rel.components().next())
        else {
            return false;
        };
        let Some(module) = Path::new(component.as_os_str())
            .file_stem()
            .and_then(|name| name.to_str())
        else {
            return false;
        };
        declares_root_module(root, &target.root, module)
    })
}

fn declares_root_module(root: &Path, file: &Path, module: &str) -> bool {
    use ast_grep_language::{LanguageExt, SupportLang};

    let path = root.join(file);
    if !std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() <= 1024 * 1024) {
        return false;
    }
    let Ok(source) = std::fs::read_to_string(path) else {
        return false;
    };
    let parsed = SupportLang::Rust.ast_grep(&source);
    let node = parsed.root();
    if node.get_inner_node().has_error() {
        return false;
    }
    node.children().any(|item| {
        item.kind() == "mod_item"
            && item.field("body").is_none()
            // A path override (including cfg_attr) is not evidence of conventional ownership.
            && !item.prev_all()
                .take_while(|node| matches!(node.kind().as_ref(), "attribute_item" | "line_comment" | "block_comment"))
                .any(|attribute| attribute.dfs().any(|node| node.kind() == "identifier" && node.text() == "path"))
            && item.field("name").is_some_and(|name| name.text() == module)
    })
}

/// Maps a changed Rust path to one focused `cargo test`, or to an explicit gap.
fn rust_selection(
    root: &Path,
    changed: &Path,
    packages: &mut HashMap<PathBuf, Option<RustPackage>>,
) -> RustSelection {
    if changed.is_absolute()
        || changed.components().any(|part| {
            !matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
    {
        return RustSelection::Gap("path is absolute or leaves the workspace".into());
    }
    let file = normalize(changed);
    if static_gap(&file).is_some() {
        return RustSelection::Static;
    }
    if removed_from(root, &file) {
        return RustSelection::Gap("deleted or renamed away; no test target to run".into());
    }
    let package = match owning_package(root, &file, packages) {
        Ok(package) => package,
        Err(reason) => return RustSelection::Gap(reason.into()),
    };
    let source_path = root.join(&file);
    let Ok(metadata) = std::fs::metadata(&source_path) else {
        return RustSelection::Gap("source is unreadable".into());
    };
    if metadata.len() > 1024 * 1024 {
        return RustSelection::Gap("source is too large to inspect".into());
    }
    let Ok(source) = std::fs::read_to_string(&source_path) else {
        return RustSelection::Gap("source is unreadable".into());
    };

    let select = |target: &RustTarget, filter: Option<String>| RustSelection::Check {
        check: cargo_check(package, target, filter.clone()),
        target: target.root.clone(),
        filter: filter.unwrap_or_default(),
    };
    if let Some(target) = package.targets.iter().find(|target| target.root == file) {
        if target.kind == RustKind::Test {
            return select(target, None);
        }
        if declares_tests_module(&source) {
            return select(target, Some("tests::".into()));
        }
        if has_test_attribute(&source) {
            return select(target, None);
        }
        return RustSelection::Gap("crate root declares no tests of its own".into());
    }

    // Files under `src/bin` belong to a registered binary only, never to the library's tree.
    let bin_dir = package.dir.join("src/bin");
    let Some((target, module_dir)) = owning_target(root, package, &file)
        .filter(|(_, dir)| !file.starts_with(&bin_dir) || dir.starts_with(&bin_dir))
    else {
        return RustSelection::Gap("not inside any registered target's source tree".into());
    };
    let Ok(relative) = file.strip_prefix(module_dir) else {
        return RustSelection::Gap("not inside any registered target's source tree".into());
    };
    let mut module: Vec<String> = relative
        .with_extension("")
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    if module.last().is_some_and(|last| last.as_str() == "mod") {
        module.pop();
    }
    if module.is_empty()
        || module
            .iter()
            .any(|part| !part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    {
        return RustSelection::Gap("module path is not a plain Rust identifier path".into());
    }
    let module_path = module.join("::");
    // Boundary changes can affect callers outside the edited module.
    let shared_directory = relative
        .parent()
        .is_some_and(|dir| dir.iter().any(|part| part == "shared"));
    if shared_directory
        || module.iter().any(|part| {
            matches!(
                part.as_str(),
                "security" | "permissions" | "sandbox" | "schema" | "schemas"
            )
        })
    {
        return select(target, None);
    }
    let filter = match target.kind {
        RustKind::Test => has_test_attribute(&source).then(|| format!("{module_path}::")),
        _ => match module.iter().position(|part| part.as_str() == "tests") {
            Some(index) if index + 1 < module.len() && has_test_attribute(&source) => {
                Some(format!("{module_path}::"))
            }
            Some(index) => Some(format!("{}::", module[..=index].join("::"))),
            None if declares_tests_module(&source) => Some(format!("{module_path}::tests::")),
            None if has_test_attribute(&source) => Some(format!("{module_path}::")),
            None => {
                return RustSelection::Gap(
                    "no tests in its module; only compilation covers it".into(),
                );
            }
        },
    };
    select(target, filter)
}

fn cargo_check(package: &RustPackage, target: &RustTarget, filter: Option<String>) -> FocusedCheck {
    let (plain, quoted) = match target.kind {
        RustKind::Lib => ("--lib".to_owned(), "--lib".to_owned()),
        RustKind::Bin => (
            format!("--bin {}", target.name),
            format!("--bin {}", shell_quote(&target.name)),
        ),
        RustKind::Test => (
            format!("--test {}", target.name),
            format!("--test {}", shell_quote(&target.name)),
        ),
        RustKind::Example => (
            format!("--example {}", target.name),
            format!("--example {}", shell_quote(&target.name)),
        ),
    };
    let label = if package.dir.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        package.dir.to_string_lossy().into_owned()
    };
    let filter_arg = filter
        .as_deref()
        .map(|text| format!(" {}", shell_quote(text)))
        .unwrap_or_default();
    let filter_name = filter
        .as_deref()
        .map(|text| format!(" {text}"))
        .unwrap_or_default();
    let package_arg = package
        .workspace_package
        .as_deref()
        .map(|name| format!(" --package {}", shell_quote(name)))
        .unwrap_or_default();
    FocusedCheck {
        name: format!("related Rust tests: {label} {plain}{filter_name}"),
        command: format!(
            "cargo test --offline --manifest-path {}{package_arg} {quoted}{filter_arg} --quiet -j1",
            shell_quote(&package.dir.join("Cargo.toml").to_string_lossy())
        ),
        timeout_secs: 0,
    }
}

/// `mod tests` declared in the file, inline or external (`mod tests;`).
fn declares_tests_module(source: &str) -> bool {
    source.match_indices("mod tests").any(|(index, _)| {
        let before = source[..index].chars().next_back();
        let after = source[index + "mod tests".len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
            && matches!(after, Some(' ' | '{' | ';'))
    })
}

fn has_test_attribute(source: &str) -> bool {
    source.contains("#[test]") || source.contains("::test]")
}

/// Path-only gaps that hold whatever the package layout is.
fn static_gap(path: &Path) -> Option<String> {
    let is_rust = path.extension().and_then(|e| e.to_str()) == Some("rs");
    if is_rust && path.file_name().and_then(|n| n.to_str()) == Some("build.rs") {
        return Some(format!(
            "build script {} is compile-only; run broader tests for it",
            path.display()
        ));
    }
    if is_rust
        && path
            .components()
            .any(|part| part.as_os_str().to_str() == Some("benches"))
    {
        return Some(format!(
            "benchmark {} is not run by related-test selection; run broader tests for it",
            path.display()
        ));
    }
    (path.file_name().and_then(|n| n.to_str()) == Some("Cargo.toml")).then(|| {
        format!(
            "manifest {} can change target layout; run broader tests",
            path.display()
        )
    })
}

fn rust_gap(path: &Path, reason: &str) -> String {
    format!(
        "Rust path {}: {reason}; no related test was selected",
        path.display()
    )
}

fn has_go_package_tests(root: &Path, dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(root.join(dir)) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|entry| {
        entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with("_test.go"))
    })
}

/// The nearest Go module owns a package, even when the workspace has no root module.
fn go_test_command(root: &Path, path: &Path) -> Option<(String, String)> {
    let directory = path.parent().unwrap_or(Path::new(""));
    let mut owner = directory;
    while !root.join(owner).join("go.mod").is_file() {
        owner = owner.parent()?;
    }
    let relative = directory.strip_prefix(owner).ok()?;
    let package = if relative.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        format!("./{}", relative.to_string_lossy())
    };
    // Observe a new execution, not a prior Go test-cache entry.
    let command = format!("go test -count=1 {}", shell_quote(&package));
    Some(if owner.as_os_str().is_empty() {
        (package, command)
    } else {
        (
            format!("{}: {package}", owner.display()),
            format!("cd {} && {command}", shell_quote(&owner.to_string_lossy())),
        )
    })
}

fn javascript_test_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.contains(".test.") || name.contains(".spec."))
        || path
            .components()
            .any(|part| part.as_os_str() == "__tests__")
}

fn javascript_test_runner(root: &Path) -> Option<(&'static str, String)> {
    let package_path = root.join("package.json");
    if std::fs::metadata(&package_path).ok()?.len() > 1024 * 1024 {
        return None;
    }
    let package: serde_json::Value =
        serde_json::from_slice(&std::fs::read(package_path).ok()?).ok()?;
    let script = package["scripts"]["test"].as_str()?;
    let runner = if script.contains("vitest") {
        "vitest"
    } else if script.contains("jest") {
        "jest"
    } else {
        return None;
    };
    let executable_name = if cfg!(windows) {
        format!("{runner}.cmd")
    } else {
        runner.to_owned()
    };
    let executable = root.join("node_modules/.bin").join(executable_name);
    if !executable.is_file() {
        return None;
    }
    let invocation = shell_invocation(&executable.to_string_lossy());
    Some((runner, invocation))
}

fn javascript_test_command(
    root: &Path,
    changed: &Path,
    (runner, invocation): &(&str, String),
) -> Option<FocusedCheck> {
    let test = if javascript_test_path(changed) {
        changed.to_path_buf()
    } else {
        let stem = changed.file_stem()?.to_str()?;
        if !stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return None;
        }
        let parent = changed.parent().unwrap_or(Path::new(""));
        let tests_dir = parent.join("__tests__");
        let extensions = ["js", "jsx", "ts", "tsx", "mjs", "cjs"];
        let mut test = None;
        for suffix in ["test", "spec"] {
            for extension in extensions {
                for candidate in [
                    parent.join(format!("{stem}.{suffix}.{extension}")),
                    tests_dir.join(format!("{stem}.{suffix}.{extension}")),
                ] {
                    if root.join(&candidate).is_file() {
                        test = Some(candidate);
                        break;
                    }
                }
                if test.is_some() {
                    break;
                }
            }
            if test.is_some() {
                break;
            }
        }
        test?
    };
    let mut command = format!("{invocation} ");
    if *runner == "vitest" {
        command.push_str("run ");
    } else {
        command.push_str("--runInBand --runTestsByPath ");
    }
    command.push_str(&shell_quote(&test.to_string_lossy()));
    Some(FocusedCheck {
        name: format!("related {runner} test: {}", test.display()),
        command,
        timeout_secs: 0,
    })
}

/// Conservative test mapping; ambiguous ownership leaves broader configured checks intact.
/// Selected tests supplement syntax/type checks, never independent behavioral evidence.
#[cfg(test)]
pub fn related_tests(root: &Path, python: &Path, changed: &[PathBuf]) -> Vec<FocusedCheck> {
    related_tests_with_runner(root, python, changed, &[])
}

pub fn related_tests_with_runner(
    root: &Path,
    python: &Path,
    changed: &[PathBuf],
    override_argv: &[String],
) -> Vec<FocusedCheck> {
    related_test_plan_with_runner(root, python, changed, override_argv).checks
}

/// Focused checks for `changed` plus the explicit gaps the selection could not cover.
pub fn related_test_plan_with_runner(
    root: &Path,
    python: &Path,
    changed: &[PathBuf],
    override_argv: &[String],
) -> RelatedTestPlan {
    related_test_plan_with_metadata(
        root,
        python,
        changed,
        override_argv,
        || javascript_test_runner(root),
        |directory| has_go_package_tests(root, directory),
    )
}

#[cfg(test)]
// Keep filesystem metadata resolution injectable for deterministic per-invocation work counts.
fn related_tests_with_metadata(
    root: &Path,
    python: &Path,
    changed: &[PathBuf],
    override_argv: &[String],
    javascript_metadata: impl FnMut() -> Option<(&'static str, String)>,
    go_has_tests: impl FnMut(&Path) -> bool,
) -> Vec<FocusedCheck> {
    related_test_plan_with_metadata(
        root,
        python,
        changed,
        override_argv,
        javascript_metadata,
        go_has_tests,
    )
    .checks
}

fn related_test_plan_with_metadata(
    root: &Path,
    python: &Path,
    changed: &[PathBuf],
    override_argv: &[String],
    mut javascript_metadata: impl FnMut() -> Option<(&'static str, String)>,
    mut go_has_tests: impl FnMut(&Path) -> bool,
) -> RelatedTestPlan {
    let mut selected = Vec::new();
    let mut gaps = Vec::new();
    // Invocation-local metadata only: later edits must be visible on the next selection pass.
    let mut javascript_runner = None;
    let mut go_packages = HashMap::new();
    let mut rust_packages = HashMap::new();
    let mut rust_scopes = Vec::new();
    for path in changed.iter().take(RELATED_TEST_PATH_LIMIT) {
        if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            match rust_selection(root, path, &mut rust_packages) {
                RustSelection::Check {
                    check,
                    target,
                    filter,
                } => {
                    rust_scopes.push((selected.len(), target, filter));
                    selected.push(check);
                }
                RustSelection::Gap(reason) => gaps.push(rust_gap(path, &reason)),
                RustSelection::Static => {}
            }
            continue;
        }
        if path.is_absolute()
            || path.components().any(|part| {
                matches!(
                    part,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            && !matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs")
            )
        {
            continue;
        }
        match path.extension().and_then(|s| s.to_str()) {
            Some("py") => {
                let owner = python_owner(root, path);
                let pytest = pytest_configured(&owner);
                let test = owner.join("tests").join(format!("test_{stem}.py"));
                if test.is_file() {
                    let relative = test.strip_prefix(&owner).unwrap_or(&test);
                    let command = if pytest {
                        format!(
                            "{} -m pytest -q {}",
                            scoped_python(root, &owner, python, override_argv),
                            shell_quote(&relative.to_string_lossy())
                        )
                    } else {
                        format!(
                            "{} -m unittest discover -s tests -p {}",
                            scoped_python(root, &owner, python, override_argv),
                            shell_quote(&format!("test_{stem}.py"))
                        )
                    };
                    selected.push(FocusedCheck {
                        name: format!("related Python tests: {stem}"),
                        command,
                        timeout_secs: 0,
                    });
                }
            }
            Some("go") => {
                let directory = path.parent().unwrap_or(Path::new(""));
                if *go_packages
                    .entry(directory)
                    .or_insert_with(|| go_has_tests(directory))
                    && let Some((package, command)) = go_test_command(root, path)
                {
                    selected.push(FocusedCheck {
                        name: format!("related Go package tests: {package}"),
                        command,
                        timeout_secs: 0,
                    });
                }
            }
            Some("js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs") => {
                if let Some(runner) = javascript_runner
                    .get_or_insert_with(&mut javascript_metadata)
                    .as_ref()
                    && let Some(check) = javascript_test_command(root, path, runner)
                {
                    selected.push(check);
                }
            }
            _ => {}
        }
    }
    // A whole-target or enclosing module run already covers narrower filters. Compare
    // structured scopes, not shell strings; path selection is bounded to 32 entries.
    for (index, target, filter) in rust_scopes.iter().rev() {
        if rust_scopes.iter().any(|(_, other, parent)| {
            target == other && filter != parent && filter.starts_with(parent)
        }) {
            selected.remove(*index);
        }
    }
    let mut seen = HashSet::new();
    selected.retain(|check| seen.insert(check.command.clone()));
    let mut limits = coverage_limits(changed);
    for gap in gaps {
        if !limits.contains(&gap) {
            limits.push(gap);
        }
    }
    RelatedTestPlan {
        checks: selected,
        limits,
    }
}

#[cfg(windows)]
fn shell_quote(argument: &str) -> String {
    format!("'{}'", argument.replace('\'', "''"))
}

#[cfg(not(windows))]
fn shell_quote(argument: &str) -> String {
    format!("'{}'", argument.replace('\'', "'\"'\"'"))
}

fn shell_invocation(executable: &str) -> String {
    #[cfg(windows)]
    {
        format!("& {}", shell_quote(executable))
    }
    #[cfg(not(windows))]
    {
        shell_quote(executable)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod selection_tests;

#[cfg(test)]
mod project_tests;

#[cfg(test)]
mod infrastructure_tests;

#[cfg(test)]
mod rust_selection_tests;

pub mod test_targets;
