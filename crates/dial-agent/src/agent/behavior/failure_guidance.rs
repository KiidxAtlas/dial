//! Safe next actions from observed failures. No retries, installation or permission grants.
use crate::agent::prompts::recovery as policy;
pub(in crate::agent) use crate::agent::prompts::recovery::PROVIDER_RECOVERY;
use crate::{
    llm::ToolCall,
    runtime::{
        execution::{Effects, Retry, ToolStatus},
        tool_output::ToolOutput,
    },
};

mod launch;
pub(in crate::agent) use launch::{Capability, LaunchCapabilities, shell_launch_recovery};

use serde::Serialize;
use serde_json::{Value, json};

/// Diagnostic suggestions only. Dispatch, permissions and retry authority never read this data.
#[derive(Debug, Serialize)]
struct Advisory<'a> {
    advisory_only: bool,
    category: &'a str,
    source_call_id: &'a str,
    evidence_ref: &'static str,
    required_observation: &'a str,
    candidates: Vec<Candidate>,
}

#[derive(Debug, Serialize)]
struct Candidate {
    tool: String,
    availability: Capability,
    #[serde(skip_serializing_if = "Option::is_none")]
    arguments: Option<Value>,
}

impl Candidate {
    fn new(tool: &str, availability: Capability) -> Self {
        Self {
            tool: tool.into(),
            availability,
            arguments: None,
        }
    }

    /// Validate exact owner arguments first, then suggest the public call. An oversized or
    /// invalid proposal is omitted, never repaired by guessing.
    fn native(tool: &str, availability: Capability, arguments: Value) -> Self {
        let schema = match tool {
            "bash" => crate::tools::schemas(&["bash"], crate::config::types::EditMode::default())
                .ok()
                .and_then(|mut schemas| schemas.pop()),
            "bg" => crate::tools::exec::background::tools(&crate::config::types::Config::default())
                .into_iter()
                .find(|tool| tool.name() == "bg")
                .map(|tool| tool.schema()),
            _ => None,
        };
        let valid = availability.usable()
            && arguments.to_string().len() <= 8192
            && schema.as_ref().is_some_and(|schema| {
                crate::tools::surface::catalog::validate_arguments(schema, &arguments).is_ok()
            });
        if valid {
            let mut call = ToolCall {
                id: String::new(),
                name: tool.to_owned(),
                arguments,
                malformed_arguments: false,
            };
            crate::agent::run::public_tools::encode(&mut call);
            Self {
                tool: call.name,
                availability,
                arguments: Some(call.arguments),
            }
        } else {
            Self::new(tool, availability)
        }
    }

    fn load_guidance(&self) -> &'static str {
        if self.availability == Capability::Loadable {
            "Use tools action=discover to find the eligible operation, then tools action=load with its exact name before calling it. "
        } else {
            ""
        }
    }
}

impl<'a> Advisory<'a> {
    fn new(
        call: &'a ToolCall,
        category: &'a str,
        evidence_ref: &'static str,
        required_observation: &'a str,
    ) -> Self {
        Self {
            advisory_only: true,
            category,
            source_call_id: &call.id,
            evidence_ref,
            required_observation,
            candidates: Vec::new(),
        }
    }

    fn attach(&self, output: &mut ToolOutput) {
        // Each native record is bounded; producer values (including colliding keys) stay intact.
        // Existing array entries are opaque data, never treated as trusted recovery decisions.
        let record = json!({
            "advisory_only": self.advisory_only,
            "category": dial_core::text::take_chars(self.category, 128),
            "source_call_id": dial_core::text::take_chars(self.source_call_id, 256),
            "evidence_ref": self.evidence_ref,
            "recovery": output.recovery(),
            "required_observation": dial_core::text::take_chars(self.required_observation, 2048),
            "candidates": self.candidates.iter().take(3).collect::<Vec<_>>(),
        });
        let data = output.data.get_or_insert_with(|| json!({}));
        if !data.is_object() {
            *data = json!({"producer_data": std::mem::take(data)});
        }
        if let Some(object) = data.as_object_mut() {
            use serde_json::map::Entry;
            match object.entry("recovery_advisory") {
                Entry::Vacant(entry) => {
                    entry.insert(json!([record]));
                }
                Entry::Occupied(mut entry) => match entry.get_mut() {
                    Value::Array(records) => records.push(record),
                    old => {
                        let original = std::mem::take(old);
                        *old = json!([original, record]);
                    }
                },
            }
        }
    }
}

/// Failed edits and writes carry one cause-specific line instead of the general retry policy;
/// the general re-read guidance lives in the editing tool's own description.
const SOURCE_KIND: &str = "source_or_call_contract";

fn streak_prefix(consecutive: u32) -> String {
    if consecutive > 1 {
        format!("Failed {consecutive} times in a row. ")
    } else {
        String::new()
    }
}

/// One recovery notice appended to a failed result, in the shared harness envelope. Single-line
/// bodies stay on one line to keep stored history small.
fn recovery_notice(kind: &str, body: &str) -> String {
    if body.contains('\n') {
        format!("\n{}", policy::notice(kind, body))
    } else {
        format!("\n<dial-notice kind=\"{kind}\">{body}</dial-notice>")
    }
}

/// Render one recovery decision from controller-owned facts, without interpreting diagnostic
/// prose as proof of rollback or success. The original result remains immediately above it.
pub(in crate::agent) fn report(
    call: &ToolCall,
    output: &mut ToolOutput,
    kind: &str,
    advice: &str,
    consecutive: u32,
) -> String {
    // A failure after a commit is not an unapplied edit or a reason to replay the same call.
    let committed_failure =
        matches!(kind, SOURCE_KIND | "tool_failure") && !output.execution.changed_paths.is_empty();
    let advice = if committed_failure {
        "Inspect the commit; correct only the remaining failure."
    } else {
        advice
    };
    Advisory::new(call, kind, "execution.recovery", advice).attach(output);
    let streak = streak_prefix(consecutive);
    let Some(recovery) = output.recovery() else {
        return recovery_notice(kind, &format!("{streak}{advice}"));
    };
    let process = output.execution.process.as_ref();
    let capture = if process.is_some_and(|p| !p.output_complete) {
        "Output incomplete. "
    } else {
        ""
    };
    const NO_COMMITS: &str = "No file commits logged; effects possible. ";

    let effects = if recovery.effects == Effects::Unknown {
        format!(
            "{}; effects uncertain, automatic continuation stopped. ",
            recovery.status.as_str()
        )
    } else {
        String::new()
    };
    let commits = match recovery.committed_paths {
        n if n > 0 => format!("{n} committed path(s); preserve them. "),
        _ if recovery.effects == Effects::None => String::new(),
        _ if recovery.retry == Retry::AfterCorrection && recovery.status != ToolStatus::Skipped => {
            NO_COMMITS.into()
        }
        _ => String::new(),
    };
    let next = match recovery.retry {
        Retry::AfterCorrection if recovery.committed_paths > 0 && !committed_failure => {
            format!("Do not replay committed work. {advice}")
        }
        Retry::AfterCorrection
            if consecutive > 1 && (kind != "tool_failure" || advice == policy::TOOL_FAILURE) =>
        {
            format!("{advice} {}", policy::REPEATED_DIAGNOSTIC)
        }
        Retry::AfterInspection if recovery.effects == Effects::Unknown => {
            format!("{} Continue only unfinished work.", policy::EFFECTS_UNKNOWN)
        }
        Retry::OnlyByDirection if recovery.effects == Effects::Unknown => {
            format!("Partial effects possible. {}", policy::INTERRUPTED)
        }
        Retry::Withheld if recovery.effects == Effects::Unknown => {
            format!(
                "Partial effects possible; inspect permitted state. {}",
                policy::PERMISSION_OR_POLICY
            )
        }
        Retry::OnlyByDirection if recovery.committed_paths == 0 => {
            format!("Preserve prior effects. {advice}")
        }
        Retry::Withheld if [CALL_CONTRACT.0, RETRY_BARRIER.0, REVIEW_HOLD.0].contains(&kind) => {
            advice.into()
        }
        Retry::Withheld => policy::PERMISSION_OR_POLICY.into(),
        Retry::AfterCorrection | Retry::AfterInspection | Retry::OnlyByDirection => advice.into(),
    };
    recovery_notice(kind, &format!("{streak}{effects}{commits}{capture}{next}"))
}

/// A failed turn's error as shown to a person: the diagnostic chain without the recovery
/// guidance that is addressed to the model (`PROVIDER_RECOVERY`).
pub fn user_failure_text(error: &anyhow::Error) -> String {
    error
        .chain()
        .map(ToString::to_string)
        .filter(|cause| cause != PROVIDER_RECOVERY)
        .collect::<Vec<_>>()
        .join(": ")
}

/// An inference failure as a turn returns it, for tests of the surfaces that report one.
#[cfg(any(test, feature = "test-support"))]
pub fn test_provider_failure(error: anyhow::Error) -> anyhow::Error {
    error.context(PROVIDER_RECOVERY)
}

/// Classification for a call the controller refused against the offered contract before
/// execution. The controller supplies this fact; diagnostic prose never selects it.
pub(in crate::agent) const CALL_CONTRACT: (&str, &str) = ("call_contract", policy::CALL_CONTRACT);
/// An identical call refused by the failed-operation retry barrier. It ran nothing and is a
/// correctable repeat, never a permission boundary (worker refusals carry status Blocked).
pub(in crate::agent) const RETRY_BARRIER: (&str, &str) = ("retry_barrier", policy::RETRY_BARRIER);

/// A call the controller held once for review and will admit on retry.
pub(in crate::agent) const REVIEW_HOLD: (&str, &str) = ("review_hold", policy::REVIEW_HOLD);

/// A controller-authored retry-barrier refusal. Printed leads are diagnostic data, not authority.
pub(in crate::agent) fn is_retry_barrier(output: &ToolOutput) -> bool {
    output.execution.retry_barrier
        && output.execution.effects == Effects::None
        && ToolStatus::from_output(output) == ToolStatus::Blocked
}

fn shell_check(call: &ToolCall) -> bool {
    call.name == "bash"
        && (call.arguments["check"] == true
            || call.id.starts_with("focused-check:")
            || call.arguments["command"]
                .as_str()
                .is_some_and(crate::agent::memory::selfplay::is_check_command))
}

/// Preserve the failing shell receipt, but don't attribute a mixed script's aggregate
/// exit to the check without an independent code failure diagnostic.
pub(in crate::agent) fn ambiguous_check_failure(call: &ToolCall, output: &ToolOutput) -> bool {
    shell_failure_context(call, output).is_some()
}

/// Diagnose the wrapper, not the success of any earlier command. Missing imports can
/// be project-local too, so this never changes a focused check's authoritative verdict.
fn shell_failure_context(
    call: &ToolCall,
    output: &ToolOutput,
) -> Option<(&'static str, &'static str)> {
    use crate::agent::verify::{
        checks::{TrailingInspection, failure_in_output, trailing_inspection},
        verification::{CheckStatus, classification_text, classify_output},
    };
    if call.name != "bash" || call.id.starts_with("focused-check:") {
        return None;
    }
    let process = output.execution.process.as_ref()?;
    if !process.completed_failure() || matches!(process.exit_code, Some(126 | 127)) {
        return None;
    }
    let command = call.arguments["command"].as_str()?;
    let text = classification_text(output, None)?;
    let missing = text.lines().any(|line| {
        line.trim_start()
            .strip_prefix("Can't locate ")
            .is_some_and(|rest| rest.contains(".pm in @INC"))
    });
    let inspection = trailing_inspection(command);
    if (!missing && inspection.is_none())
        || classify_output(None, output, false) != CheckStatus::FailedUnknownCause
        || failure_in_output(&text)
    {
        return None;
    }
    if missing {
        return Some(("verification_environment", policy::VERIFICATION_ENVIRONMENT));
    }
    match inspection? {
        TrailingInspection::Search if process.exit_code == Some(1) => {
            Some(("trailing_search_no_match", policy::VERIFICATION_AMBIGUOUS))
        }
        _ if shell_check(call) => Some(("verification_ambiguous", policy::VERIFICATION_AMBIGUOUS)),
        _ => None,
    }
}

/// A secondary interpretation, never a change to exit status, permissions or check credit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::agent) enum ResultKind {
    Success,
    NegativeDiscovery,
    FailedVerification,
    ExecutionError,
    Uncertain,
}

pub(in crate::agent) fn result_kind(
    call: &ToolCall,
    output: &ToolOutput,
    check_failed: bool,
) -> ResultKind {
    use crate::runtime::execution::Completeness;
    let status = ToolStatus::from_output(output);
    if output.execution.effects == Effects::Unknown {
        return ResultKind::Uncertain;
    }
    // The dispatcher already accepts some silent misses (e.g. test -f). Keep their
    // raw success flag but distinguish them from ordinary successes in traces.
    let accepted_miss = status == ToolStatus::Ok
        && call.name == "bash"
        && output
            .data
            .as_ref()
            .is_some_and(|d| d["nothing_found"] == true);
    if status == ToolStatus::Ok && !accepted_miss {
        return if check_failed {
            ResultKind::FailedVerification
        } else {
            ResultKind::Success
        };
    }
    if status != ToolStatus::Error && !accepted_miss {
        return ResultKind::Uncertain;
    }
    if call.name == "verify"
        && crate::telemetry::error_class(&call.name, status, output) == Some("check_failed")
    {
        return ResultKind::FailedVerification;
    }
    let Some(process) = &output.execution.process else {
        return ResultKind::ExecutionError;
    };
    if !process.started {
        return ResultKind::ExecutionError;
    }
    if !process.completed_failure() {
        return ResultKind::Uncertain;
    }
    if matches!(process.exit_code, Some(126 | 127)) {
        return ResultKind::ExecutionError;
    }
    if ambiguous_check_failure(call, output) {
        return ResultKind::Uncertain;
    }
    if check_failed || shell_check(call) {
        return ResultKind::FailedVerification;
    }
    if call.name == "bash"
        && process.exit_code == Some(1)
        && call.arguments["background"] != true
        && call.arguments["pty"] != true
        && !call.malformed_arguments
        && output.execution.changed_paths.is_empty()
        && output
            .execution
            .output
            .as_ref()
            .is_some_and(|o| o.capture == Completeness::Complete && o.original_bytes == Some(0))
        && call.arguments.get("expected_exit_codes").is_none()
        && call.arguments.get("check_paths").is_none()
        && let Some(words) = call.arguments["command"]
            .as_str()
            .and_then(crate::agent::safety::approval::shell_words)
    {
        // Only a single literal argv. No redirects hiding errors, pipelines, or compound probes.
        let negative = match words.as_slice() {
            [cmd, flag, name] if cmd == "command" && flag == "-v" => {
                !name.starts_with('-') && !name.is_empty()
            }
            [cmd, flag, path] if cmd == "test" => {
                matches!(flag.as_str(), "-e" | "-d" | "-f" | "-x") && !path.is_empty()
            }
            [cmd, args @ ..] if matches!(cmd.as_str(), "grep" | "rg") => {
                let mut operands = args
                    .iter()
                    .skip_while(|a| matches!(a.as_str(), "-q" | "-F" | "-i" | "-n" | "-E"));
                matches!((operands.next(), operands.next(), operands.next()), (Some(pattern), Some(file), None) if !pattern.starts_with('-') && !file.starts_with('-'))
            }
            _ => false,
        };
        if negative {
            return ResultKind::NegativeDiscovery;
        }
    }
    if accepted_miss {
        ResultKind::Uncertain
    } else {
        ResultKind::ExecutionError
    }
}

pub(in crate::agent) fn classify(
    call: &ToolCall,
    output: &ToolOutput,
) -> Option<(&'static str, &'static str)> {
    if output.execution.effects == Effects::Unknown {
        return Some(("effects_unknown", policy::EFFECTS_UNKNOWN));
    }
    match ToolStatus::from_output(output) {
        ToolStatus::Blocked if is_retry_barrier(output) => return Some(RETRY_BARRIER),
        ToolStatus::Blocked if output.execution.review_hold => return Some(REVIEW_HOLD),
        ToolStatus::Blocked => {
            return Some(("permission_or_policy", policy::PERMISSION_OR_POLICY));
        }
        ToolStatus::Aborted => {
            return Some(("interrupted", policy::INTERRUPTED));
        }
        ToolStatus::Timeout => {
            return Some(("timeout", policy::TIMEOUT));
        }
        ToolStatus::Skipped => {
            return Some(("not_executed", policy::NOT_EXECUTED));
        }
        ToolStatus::Ok => return None,
        ToolStatus::Error => {}
    }
    if let Some(context) = shell_failure_context(call, output) {
        return Some(context);
    }
    if shell_check(call) {
        use crate::agent::verify::verification::{CheckStatus, FocusedCheck, classify_output};
        let check = call
            .id
            .strip_prefix("focused-check:")
            .map(|name| FocusedCheck {
                name: name.to_owned(),
                command: call.arguments["command"].as_str().unwrap_or("").to_owned(),
                timeout_secs: 0,
            });
        return match classify_output(check.as_ref(), output, false) {
            CheckStatus::EnvironmentUnavailable => {
                Some(("verification_environment", policy::VERIFICATION_ENVIRONMENT))
            }
            CheckStatus::CodeFailed if check.is_some() => {
                Some(("verification_code", policy::VERIFICATION_CODE))
            }
            CheckStatus::CodeFailed | CheckStatus::FailedUnknownCause => Some((
                "verification_failed_unclassified",
                policy::VERIFICATION_FAILED_UNCLASSIFIED,
            )),
            _ => Some(("verification_unavailable", policy::VERIFICATION_UNAVAILABLE)),
        };
    }
    if call.name == "write" {
        return Some((SOURCE_KIND, policy::WRITE_NOT_APPLIED));
    }
    if matches!(call.name.as_str(), "edit" | "ast_edit") {
        return Some((SOURCE_KIND, policy::EDIT_NOT_APPLIED));
    }
    Some(("tool_failure", policy::TOOL_FAILURE))
}

/// Coach a known tool invoked as a shell executable, using both the original call and a
/// completed process failure: exit 127 "command not found", or a Dial tool name that bash
/// resolves to a job-control builtin (`bg: no job control`). This is advice only: catalog
/// membership grants no permission.
fn shell_tool_mistake(
    call: &ToolCall,
    output: &ToolOutput,
    known: impl Fn(&str) -> bool,
) -> Option<String> {
    /// Dial tool names that bash runs as a builtin failing without job control.
    const SHADOWED_BUILTINS: &[&str] = &["bg"];
    if call.name != "bash"
        || ToolStatus::from_output(output) != ToolStatus::Error
        || output.execution.effects == Effects::Unknown
    {
        return None;
    }
    let process = output.execution.process.as_ref()?;
    if !process.started
        || process.signal.is_some()
        || process.timed_out
        || process.cancelled
        || !process.output_complete
    {
        return None;
    }
    let words = crate::agent::safety::approval::shell_words(call.arguments["command"].as_str()?)?;
    let name = words.first()?;
    if !known(name) {
        return None;
    }
    let missing = format!("{name}: command not found");
    let no_job_control = format!("{name}: no job control");
    let observed = |line: &str| match process.exit_code {
        Some(127) => {
            line == missing
                || line.ends_with(&format!(": {missing}"))
                || line.ends_with(&format!("command not found: {name}"))
        }
        Some(code) if code != 0 && SHADOWED_BUILTINS.contains(&name.as_str()) => {
            line == no_job_control || line.ends_with(&format!(": {no_job_control}"))
        }
        _ => false,
    };
    if !output.text.lines().any(|line| observed(line.trim())) {
        return None;
    }
    Some(name.to_owned())
}

/// Resolve shell-tool coaching against the actual root or fixed worker surface. Unknown names
/// are not Dial tools; loadability is supplied only by the existing exposure/readiness owners.
pub(in crate::agent) fn shell_tool_recovery(
    call: &ToolCall,
    output: &mut ToolOutput,
    state: impl Fn(&str) -> Option<Capability>,
) -> Option<String> {
    let name = shell_tool_mistake(call, output, |name| state(name).is_some())?;
    let candidate = Candidate::new(&name, state(&name)?);
    let next = match candidate.availability {
        Capability::Offered => {
            "Call it directly using its schema; don't guess arguments from shell words.".to_owned()
        }
        Capability::Loadable => candidate.load_guidance().to_owned(),
        Capability::Prohibited => {
            "This tool is prohibited; report the limit, don't load or bypass it.".to_owned()
        }
        Capability::Unavailable => {
            "This tool is unavailable; resolve or report the prerequisite. No usable loader."
                .to_owned()
        }
    };
    let mut advisory = Advisory::new(
        call,
        "tool_not_shell",
        "execution.process + diagnostic",
        &next,
    );
    advisory.candidates.push(candidate);
    advisory.attach(output);
    Some(policy::shell_tool_mistake(&name, &next))
}

/// Only suggest a cell already on this surface. Resolving its launcher does not run it.
pub(in crate::agent) fn offered_eval_language(
    capability: Option<Capability>,
    workspace: &std::path::Path,
    config: &crate::config::types::Config,
) -> Option<&'static str> {
    if capability != Some(Capability::Offered) {
        return None;
    }
    crate::tools::exec::eval::installed_languages(workspace, config)
        .into_iter()
        .next()
}

/// A completed shell command whose program is missing (exit 127 "command not found").
/// Advice only: reuse recorded availability or batch one same-environment probe; result text
/// remains diagnostic data and grants no installation or permission.
pub(in crate::agent) fn missing_program_recovery(
    call: &ToolCall,
    output: &ToolOutput,
    eval_language: impl FnOnce() -> Option<&'static str>,
) -> Option<String> {
    if call.name != "bash"
        || ToolStatus::from_output(output) != ToolStatus::Error
        || output.execution.effects == Effects::Unknown
    {
        return None;
    }
    let process = output.execution.process.as_ref()?;
    if !process.completed_failure() || process.exit_code != Some(127) {
        return None;
    }
    Some(policy::missing_program(
        &missing_program(&output.text)?,
        eval_language,
    ))
}

fn missing_program(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let line = line.trim();
        // bash `NAME: command not found`, zsh `command not found: NAME`, dash `sh: 1: NAME: not found`.
        let name = match line.strip_suffix(": command not found") {
            Some(prefix) => prefix.rsplit(": ").next()?,
            None => match line.rsplit_once("command not found: ") {
                Some((_, name)) => name,
                None => line
                    .strip_suffix(": not found")
                    .filter(|prefix| prefix.contains(": "))?
                    .rsplit(": ")
                    .next()?,
            },
        };
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._+-/".contains(c));
        valid.then(|| name.to_owned())
    })
}

/// A substantial shared setup is a reason to suggest a smaller experiment, not evidence
/// that the cause is unchanged. Never feed this lossy key into command identity.
fn script_setup(command: &str, exit: i32) -> Option<String> {
    let (launcher, body) = command.trim_start().split_once('\n')?;
    if !launcher.contains("<<") || launcher.len() > 256 || body.len() < 1024 {
        return None;
    }
    let setup: String = body.chars().take(512).collect();
    if setup.lines().filter(|line| !line.trim().is_empty()).count() < 8 {
        return None;
    }
    Some(format!("script:{exit}:{launcher}\n{setup}"))
}

/// Diagnostic equivalence is advisory only. Scope evidence to the same execution
/// context and hash subjects rather than retaining additional paths or scripts.
pub(in crate::agent) fn obstacle(
    root: &std::path::Path,
    call: &ToolCall,
    output: &ToolOutput,
) -> Option<([u8; 32], &'static str)> {
    let args = &call.arguments;
    let (subject, pivot) = match call.name.as_str() {
        "bash" => {
            let process = output.execution.process.as_ref()?;
            if !process.completed_failure() {
                return None;
            }
            if process.exit_code == Some(127) {
                let program = missing_program(&output.text)?;
                (
                    program,
                    "Same obstacle: changing arguments cannot supply a missing executable. Use an available equivalent for inspection; keep required checks unverified until run.",
                )
            } else if let Some(scratch) =
                crate::tools::exec::shell::scratch_obstacle(root, &output.text)
            {
                (
                    scratch,
                    "Same obstacle: changing only a scratch filename may not help. Check both operands; for temporary output use \"$TMPDIR\".",
                )
            } else {
                (
                    script_setup(args["command"].as_str()?, process.exit_code?)?,
                    "Similar scripts failed. Isolate the first failing step on one input and check intermediate values before rerunning the full script.",
                )
            }
        }
        "eval" => {
            let error = output.data.as_ref()?["error"].as_str()?;
            (
                crate::tools::exec::shell::scratch_obstacle(root, error)?,
                "Same obstacle: inspect earlier effects; use the runtime's TMPDIR for temporary output, not another hard-coded path.",
            )
        }
        _ => return None,
    };
    Some((obstacle_key(call, &subject), pivot))
}

fn obstacle_key(call: &ToolCall, subject: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let args = &call.arguments;
    let scope = json!([
        call.name,
        args["cwd"],
        args["session"],
        args["language"],
        subject
    ]);
    Sha256::digest(scope.to_string()).into()
}

/// A pipeline can exit zero even when the installer failed. Remember only the last
/// install subject outside retry barriers; never treat a pipeline as a failed call.
#[derive(Default)]
pub(in crate::agent) struct InstallAttempts {
    last: Option<[u8; 32]>,
    advised: bool,
}

impl InstallAttempts {
    pub(in crate::agent) fn observe(
        &mut self,
        call: &ToolCall,
        output: &ToolOutput,
    ) -> Option<String> {
        if call.name != "bash" {
            return None;
        }
        let process = output.execution.process.as_ref()?;
        let command = call.arguments["command"].as_str()?;
        let piped = command.contains('|');
        match ToolStatus::from_output(output) {
            ToolStatus::Error if process.completed_failure() => {}
            ToolStatus::Ok
                if process.started
                    && process.exit_code == Some(0)
                    && process.output_complete
                    && !process.cancelled
                    && !process.timed_out
                    && process.signal.is_none() => {}
            _ => return None,
        }
        let subject = install_subject(command)?;
        if !piped && process.exit_code == Some(0) {
            *self = Self::default();
            return None;
        }
        let key = obstacle_key(call, &subject);
        if self.last.replace(key) != Some(key) {
            self.advised = false;
            return piped.then(|| {
                recovery_notice(
                    "install_status",
                    "Pipeline status may hide an installer failure. Verify availability in the consuming runtime before relying on the dependency.",
                )
            });
        }
        if self.advised {
            return None;
        }
        self.advised = true;
        Some(recovery_notice(
            "repeated_install",
            "Repeated dependency install: a pipeline can mask failure. Verify availability; if still missing, switch to existing tools or the standard library instead of retrying in another directory. Report any required check left unverified.",
        ))
    }
}

/// Match simple installer invocations by first package, not target or output filter.
fn install_subject(command: &str) -> Option<String> {
    let mut words = shlex::Shlex::new(command.split('|').next()?);
    let launcher = words.find(|word| !word.contains('='))?;
    let manager = match launcher.rsplit('/').next()? {
        "pip" | "pip3" => "pip",
        "python" | "python3" if words.next()?.as_str() == "-m" && words.next()? == "pip" => "pip",
        "uv" if words.next()? == "pip" => "pip",
        "npm" | "pnpm" => "npm",
        _ => return None,
    };
    match words.next()?.as_str() {
        "install" => {}
        "i" | "add" if manager == "npm" => {}
        _ => return None,
    }
    while let Some(word) = words.next() {
        match word.as_str() {
            "-t" | "--target" | "--prefix" | "--cache-dir" | "--index-url" | "-i" => {
                words.next()?;
            }
            _ if word.starts_with('-') => continue,
            _ => return Some(format!("{manager}:{word}")),
        }
    }
    None
}

/// Command-shape facts a model routinely misreads, for `bash`, `browser` and `eval` results: a
/// pipeline whose exit 1 came from a final line filter, a `&` job that the call's process-group
/// cleanup stops, a browser request nothing was listening for, and an `eval` cell that tried to
/// start a program under the kernel's process-fork fence. Advice only; status, barriers and
/// effects are unchanged.
pub(in crate::agent) fn command_shape_hint(call: &ToolCall, output: &ToolOutput) -> Option<String> {
    let notice = |kind: &str, body: String| recovery_notice(kind, &body);
    // A raised cell is reported with unknown effects, so this check precedes the effects guard.
    if call.name == "eval" {
        if output.is_error
            && call.arguments["language"] == "js"
            && output.data.as_ref().is_some_and(|data| {
                data["error"].as_str().is_some_and(|error| {
                    error.contains("SyntaxError: Cannot use import statement outside a module")
                })
            })
        {
            return Some(notice(
                "eval_module",
                "Cells are scripts. For Node use await import('node:…'), not a static import. Embedded JS supports require('fs') and require('path') only.".into(),
            ));
        }
        return (output.is_error && eval_spawn_denied(&output.text))
            .then(|| notice("eval_no_subprocess", policy::EVAL_NO_SUBPROCESS.to_owned()));
    }
    if output.execution.effects == Effects::Unknown {
        return None;
    }
    if call.name == "browser" {
        let refused = output.is_error
            && (output.text.contains("Connection refused")
                || output.text.contains("ERR_CONNECTION_REFUSED"));
        return refused.then(|| notice("nothing_listening", policy::NOTHING_LISTENING.to_owned()));
    }
    if call.name != "bash" {
        return None;
    }
    let command = call.arguments["command"].as_str()?;
    let started = output.execution.process.as_ref().is_some_and(|p| p.started);
    if started
        && crate::agent::safety::approval::starts_async_job(command)
        && fixed_sleep_secs(command).is_some_and(|secs| secs >= 20)
    {
        return Some(notice("async_sleep", policy::ASYNC_SLEEP.to_owned()));
    }
    if started && detaches(command) {
        return Some(notice("detached_job", policy::DETACHED_JOB.to_owned()));
    }
    if started && crate::agent::safety::approval::leaves_async_job(command) {
        return Some(notice("async_job", policy::ASYNC_JOB.to_owned()));
    }
    let process = output.execution.process.as_ref()?;
    if ToolStatus::from_output(output) == ToolStatus::Error && process.completed_failure() {
        let text = &output.text;
        if text.contains("No space left on device")
            || text.contains("There is not enough space on the disk")
        {
            return Some(notice("storage_pressure", "Check free space on the output volume and inspect partial work before another build. Do not delete active caches.".into()));
        }
        if text.contains("index.lock")
            && text.contains("File exists")
            && text.contains("Unable to create")
        {
            return Some(notice("index_contention", "Check for other Git writers, then refresh status and the staged diff. Do not delete the lock or replay a mutation blindly.".into()));
        }
        if text.contains("error: unexpected argument") && text.contains("Usage: cargo test ") {
            return Some(notice("cargo_test_filters", "Cargo accepts one positional test filter. For libtest, put multiple filters after `--` and confirm the intended tests ran.".into()));
        }
    }
    let filtered = ToolStatus::from_output(output) == ToolStatus::Error
        && process.started
        && process.exit_code == Some(1)
        && process.signal.is_none()
        && !process.timed_out
        && process.output_complete;
    let filter = filtered
        .then(|| crate::agent::safety::approval::final_pipe_filter(command))
        .flatten()?;
    Some(notice("filter_exit", policy::filter_exit(filter)))
}

/// The longest literal `sleep N` (seconds, optional `s`/`m` suffix) in `command`.
fn fixed_sleep_secs(command: &str) -> Option<u64> {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
        .filter(|word| !word.is_empty())
        .collect();
    words
        .windows(2)
        .filter(|pair| pair[0] == "sleep")
        .filter_map(|pair| {
            let (digits, scale) = match pair[1].strip_suffix('m') {
                Some(minutes) => (minutes, 60),
                None => (pair[1].strip_suffix('s').unwrap_or(pair[1]), 1),
            };
            digits.parse::<u64>().ok().map(|n| n * scale)
        })
        .max()
}

/// A command that invokes `setsid` or `disown` in command position (including behind transparent
/// wrappers such as `nohup` or `env`), so it may leave a process outside Dial's process group.
/// Lookups and arguments such as `which nohup setsid` or `command -v setsid` do not match.
pub(in crate::agent) fn detaches(command: &str) -> bool {
    command
        .split([';', '&', '|', '(', ')', '\n'])
        .any(|segment| {
            let mut words = segment.split_whitespace().peekable();
            while let Some(word) = words.next() {
                if is_env_assignment(word) {
                    continue;
                }
                let base = word.rsplit('/').next().unwrap_or(word);
                if matches!(base, "setsid" | "disown") {
                    return true;
                }
                match base {
                    "nohup" | "exec" | "time" => continue,
                    "env" | "sudo" => {
                        while words
                            .peek()
                            .is_some_and(|w| w.starts_with('-') || is_env_assignment(w))
                        {
                            words.next();
                        }
                        continue;
                    }
                    "command" => {
                        // `command -v`/`-V` is a lookup, not an execution.
                        if words.peek().is_some_and(|w| w.starts_with('-')) {
                            return false;
                        }
                        continue;
                    }
                    _ => return false,
                }
            }
            false
        })
}

fn is_env_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A cell error from the process-fork fence: Python's `PermissionError` raised while forking or
/// spawning, or Node's `EPERM` from `child_process`.
fn eval_spawn_denied(text: &str) -> bool {
    let python = text.contains("PermissionError")
        && ["_fork_exec", "posix_spawn", "os.fork", "_execute_child"]
            .iter()
            .any(|marker| text.contains(marker));
    let node = text.contains("EPERM") && text.contains("spawn");
    python || node
}

/// A file tool refused a path outside the workspace and suggested a directory request, but this
/// run has no interactive approver (`approvable` false), so that request would only fail. Names
/// the fact; the boundary and its policy guidance are unchanged.
pub(in crate::agent) fn directory_request_unavailable(
    output: &ToolOutput,
    approvable: bool,
) -> Option<String> {
    (!approvable
        && output
            .text
            .contains(crate::tools::Workspace::OUTSIDE_WORKSPACE_ASK_HINT))
    .then_some(policy::DIRECTORY_REQUEST_UNAVAILABLE)
    .map(str::to_owned)
}

#[cfg(test)]
mod tests;
