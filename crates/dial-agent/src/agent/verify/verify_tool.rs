//! `verify`: run named tests, or the focused checks the completion gate would select right now.
//!
//! Targets are test files or `file::test` entries (the runner is chosen by
//! `verification::test_targets`), names of gate checks, or `failed` for the latest code failures.
//! Without targets the selection is the gate's (`focused_checks` plus retained failures). Every
//! run goes through `run_focused_check`, so approvals, the sandbox, classification and the
//! evidence ledger are the ones final verification reads. Passing controller observations can be
//! reused only with a complete operator-declared input contract; explicit targets always execute.
//! `edit`/`write` `verify` entries run through the same path once per assistant batch.
//!
//! `repro` registers a model-written reproduction for this turn only. It joins the gate's
//! selection, is approved like a `bash` call, and earns behavioral credit only after a code
//! failure at an earlier effect revision and a pass at the final one (`evidence::ReproState`).
use crate::agent::verify::evidence::{MAX_REPROS, ReproState};
use crate::agent::verify::verification::test_targets::{self, TestCounts};
use crate::agent::verify::verification::{CheckStatus, FocusedCheck, unverified_note};
use crate::agent::*;
use crate::tools::edit::editing::MAX_VERIFY_TARGETS;

mod plan;

pub(in crate::agent) const NAME: &str = "verify";
/// The target that reruns every check whose latest result is a code failure.
const FAILED: &str = "failed";

/// Kept diagnostic bytes per non-passing check.
const DIAGNOSTIC_BYTES: usize = 1500;
/// Registered reproductions get the deadline a model `bash` call gets by default.
const REPRO_TIMEOUT_SECS: u64 = 300;
const REPRO_PREFIX: &str = "repro: ";
pub(super) const ACCEPTANCE_PREFIX: &str = "acceptance: ";
const REPRO_NAME_BYTES: usize = 128;
const REPRO_COMMAND_BYTES: usize = 4000;

/// `predictions` adds the optional `expect` argument (`experimental.check_predictions`).
pub(in crate::agent) fn schema(predictions: bool) -> Value {
    let mut schema = json!({"type":"function","function":{"name":NAME,"description":"Run tests and project checks. Omit targets for required checks. Unchanged passes may be reused and count toward completion. To focus, target test files, directories, `file::test`, named checks, clippy/fmt/lint/typecheck/build/check/test or `dir:kind`. Use `failed` to rerun failures. repro registers a shell-approved command that fails before the fix and passes after (4 per turn, same name replaces, reruns at finish). acceptance runs a standalone artifact check. Use plan:true alone to inspect recorded evidence without running checks.","parameters":{"type":"object","properties":{"targets":{"type":"array","maxItems":MAX_VERIFY_TARGETS,"items":{"type":"string"},"description":"Test files/dirs, `file::test`, project checks (`dir:clippy|fmt|lint|typecheck|build|test`), check names or `failed`."},"repro":{"type":"object","properties":{"name":{"type":"string"},"command":{"type":"string","description":"Exits non-zero while the bug is present, zero once fixed."}},"required":["name","command"],"additionalProperties":false}},"additionalProperties":false}}});
    if predictions {
        schema["function"]["parameters"]["properties"]["expect"] =
            crate::tools::surface::contracts::check_prediction_property();
    }
    schema["function"]["parameters"]["properties"]["acceptance"] = json!({"type":"object",
        "description":"Run a standalone artifact check. Exit nonzero on failure. Do not combine with targets/repro/expect. Reuse passes until inputs or criteria change. Reruns after edits when enabled. Separate from task/operator checks.",
        "properties":{"name":{"type":"string"},"command":{"type":"string"}},"required":["name","command"],"additionalProperties":false});
    schema["function"]["parameters"]["properties"]["plan"] = json!({"type":"boolean",
        "description":"Use alone to see which checks cover each requirement. Recorded evidence only, not a fresh run."});
    schema
}

/// The `targets` argument: `None` when omitted, an error for a non-list or non-string entry.
fn requested_targets(args: &Value) -> Result<Option<Vec<String>>, String> {
    let entries = match args.get("targets") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(entries)) => entries,
        Some(_) => {
            return Err("targets must be an array of test files, check names or `failed`".into());
        }
    };
    if entries.len() > MAX_VERIFY_TARGETS {
        return Err(format!(
            "targets accepts at most {MAX_VERIFY_TARGETS} entries"
        ));
    }
    entries
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(|entry| entry.trim().to_owned())
                .filter(|entry| !entry.is_empty())
                .ok_or_else(|| "targets entries must be non-empty strings".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

struct TargetSelectionRefusal<'a> {
    /// `None` is the `failed` selector, which filters checks rather than naming one.
    recognized: Vec<(&'a str, Option<String>)>,
    unresolved: Vec<(&'a str, String)>,
}

fn listed_check_names(checks: &[FocusedCheck]) -> String {
    checks
        .iter()
        .map(|check| check.name.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

/// Runner totals for one result: the summary's test counts, else the check itself as one.
fn result_counts(status: CheckStatus, output: Option<&ToolOutput>) -> TestCounts {
    let passed = status == CheckStatus::Passed;
    let mut counts = output
        .and_then(|output| test_targets::test_counts(&output.text))
        .unwrap_or(TestCounts {
            passed: u64::from(passed),
            failed: u64::from(!passed),
        });
    // A failed run whose summary shows no failure (a build error, a timeout) is still a failure.
    if !passed && counts.failed == 0 {
        counts.failed = 1;
    }
    counts
}

/// Compare a declared `expect` with the observed outcome. `None` without a prediction (or when
/// predictions are off) or when no pass/fail verdict can be established.
fn prediction(enabled: bool, args: &Value, all_passed: bool, inconclusive: bool) -> Option<Value> {
    let expected = args["expect"]
        .as_str()
        .filter(|_| enabled && !inconclusive)?;
    let expected_pass = match expected {
        "pass" => true,
        "fail" => false,
        _ => return None,
    };
    let observed = if all_passed { "pass" } else { "fail" };
    Some(json!({"expected":expected,"observed":observed,"matched":expected_pass == all_passed}))
}

/// The reproduction `args` asks to register, if any. Command text is untrusted model input; it
/// is only validated for shape here and authorized like a shell call when it runs.
pub(super) fn requested_repro(args: &Value) -> Option<Result<FocusedCheck, String>> {
    requested_helper(args.get("repro")?, REPRO_PREFIX)
}

pub(super) fn requested_acceptance(value: &Value) -> Option<Result<FocusedCheck, String>> {
    requested_helper(value, ACCEPTANCE_PREFIX)
        .map(|result| result.map_err(|error| error.replace("repro", "acceptance")))
}

fn requested_helper(repro: &Value, prefix: &str) -> Option<Result<FocusedCheck, String>> {
    if repro.is_null() {
        return None;
    }
    if !repro.is_object() {
        // Schema-directed normalization already decodes a JSON-encoded object; what remains is a
        // string that is not valid JSON or another type. Name that instead of a misleading
        // `repro.name` error.
        let detail = match repro.as_str().map(serde_json::from_str::<Value>) {
            Some(Err(error)) => format!("a string that is not valid JSON ({error})"),
            Some(Ok(_)) => "a JSON-encoded value that is not an object".to_owned(),
            None => "not an object".to_owned(),
        };
        return Some(Err(format!(
            "repro must be an object {{\"name\": \"<short-name>\", \"command\": \"<shell command>\"}}; got {detail}"
        )));
    }
    let name = repro["name"].as_str().unwrap_or_default().trim();
    let name = name.strip_prefix(prefix.trim_end()).map_or(name, str::trim);
    let command = repro["command"].as_str().unwrap_or_default().trim();
    Some(
        if name.is_empty()
            || name.len() > REPRO_NAME_BYTES
            || name.chars().any(|c| c.is_control() || c == ';')
        {
            Err(format!(
                "repro.name must be 1-{REPRO_NAME_BYTES} bytes without control characters or ';'"
            ))
        } else if command.is_empty() || command.len() > REPRO_COMMAND_BYTES {
            Err(format!(
                "repro.command must be a non-empty shell command of at most {REPRO_COMMAND_BYTES} bytes"
            ))
        } else {
            Ok(FocusedCheck {
                name: format!("{prefix}{name}"),
                command: command.to_owned(),
                timeout_secs: REPRO_TIMEOUT_SECS,
            })
        },
    )
}

/// The check option `call` carries, if any: a non-empty `verify` list, or the `acceptance` shell
/// check of an `edit`/`write`. Such a call runs checks after it settles, so it closes its
/// dispatch wave and is never run ahead of the response.
pub(in crate::agent) fn check_option(call: &ToolCall) -> Option<&'static str> {
    if call.arguments["verify"]
        .as_array()
        .is_some_and(|entries| !entries.is_empty())
    {
        Some("verify")
    } else if matches!(call.name.as_str(), "edit" | "write")
        && call
            .arguments
            .get("acceptance")
            .is_some_and(|check| !check.is_null())
    {
        Some("acceptance")
    } else {
        None
    }
}

/// Why the `acceptance` check of an `edit`/`write` is malformed, by the rules a `verify`
/// acceptance registration applies. Checked before the mutation so a bad option changes nothing.
pub(in crate::agent) fn acceptance_error(args: &Value) -> Option<String> {
    let check = match crate::tools::edit::editing::acceptance_check(args) {
        Ok(check) => check?,
        Err(error) => return Some(error),
    };
    requested_acceptance(check)?.err()
}

/// Checks the `edit`/`write` calls of one assistant batch asked for.
#[derive(Default)]
pub(in crate::agent) struct Requested {
    /// `verify` entries: test targets and check names.
    targets: Vec<String>,
    /// `acceptance` checks: model-authored `{name, command}` shell text with optional target path.
    acceptance: Vec<(Value, Option<String>)>,
}

impl Requested {
    fn len(&self) -> usize {
        self.targets.len() + self.acceptance.len()
    }
}

/// `verify` entries and `acceptance` checks of the `edit`/`write` calls in one assistant batch.
/// They run once, after the batch's last mutation, so a test written earlier in the same
/// response is on disk first.
#[derive(Default)]
pub(in crate::agent) struct VerifyBatch {
    /// Ids of the batch's `edit`/`write` calls, in order. A mutation outside them (a direct or
    /// callback dispatch) is its own batch.
    mutations: Vec<String>,
    pending: Requested,
    /// Exists for the assistant batch, including a batch containing only eval callbacks.
    /// Outside a batch the returned execution receipt owns its settlement lifetime.
    settled: Option<std::collections::HashSet<u64>>,
}

/// What a finished mutation means for the batch's `verify` entries.
pub(in crate::agent) enum VerifyStep {
    /// Not the last mutation and nothing requested: nothing to report.
    Nothing,
    /// Requested entries wait for the batch's last mutation.
    Deferred,
    /// The batch's last mutation succeeded: run these checks now.
    Run(Requested),
    /// The batch's last mutation failed: the requested entries are not run.
    Skipped(usize),
}

impl VerifyBatch {
    pub(in crate::agent) fn begin(&mut self, calls: &[ToolCall]) {
        self.mutations = calls
            .iter()
            .filter(|call| matches!(call.name.as_str(), "edit" | "write"))
            .map(|call| call.id.clone())
            .collect();
        self.pending = Requested::default();
        self.settled = Some(Default::default());
    }

    pub(in crate::agent) fn settle_once(
        &mut self,
        execution: &mut crate::runtime::execution::Execution,
    ) -> bool {
        if execution.mutation_settled {
            return false;
        }
        let invocation = *execution
            .invocation
            .get_or_insert_with(crate::runtime::execution::Invocation::fresh);
        execution.mutation_settled = true;
        // Without an assistant batch the receipt itself owns the settlement lifetime.
        self.settled
            .as_mut()
            .is_none_or(|settled| settled.insert(invocation.id))
    }

    pub(in crate::agent) fn end(&mut self) {
        *self = Self::default();
    }

    /// Record a finished `edit`/`write`. Entries of a failed call are not collected.
    pub(in crate::agent) fn mutation_finished(
        &mut self,
        call: &ToolCall,
        succeeded: bool,
    ) -> VerifyStep {
        let targets =
            crate::tools::edit::editing::verify_targets(&call.arguments).unwrap_or_default();
        let acceptance = crate::tools::edit::editing::acceptance_check(&call.arguments)
            .ok()
            .flatten();
        let requested = targets.len() + usize::from(acceptance.is_some());
        let in_batch = self.mutations.contains(&call.id);
        let mut pending = if in_batch {
            std::mem::take(&mut self.pending)
        } else {
            Requested::default()
        };
        if succeeded {
            for entry in targets {
                if !pending.targets.contains(&entry) {
                    pending.targets.push(entry);
                }
            }
            if let Some(check) = acceptance {
                let target_path = call.arguments["path"].as_str().map(str::to_owned);
                let duplicate = pending.acceptance.iter().any(|(existing, existing_path)| {
                    existing == check && existing_path == &target_path
                });
                if !duplicate {
                    // Compare adjacent requests as registration sees them. Never fold shell syntax
                    // or suppress an invalid request, or reuse across a different shell helper.
                    let parsed = |value: &Value| requested_acceptance(value)?.ok();
                    let previous = pending
                        .acceptance
                        .last()
                        .and_then(|(value, _)| parsed(value));
                    let previous_path = pending.acceptance.last().map(|(_, path)| path);
                    if previous.is_none()
                        || previous != parsed(check)
                        || previous_path != Some(&target_path)
                    {
                        pending.acceptance.push((check.clone(), target_path));
                    }
                }
            }
        }
        if in_batch && self.mutations.last() != Some(&call.id) {
            self.pending = pending;
            return if succeeded && requested > 0 {
                VerifyStep::Deferred
            } else {
                VerifyStep::Nothing
            };
        }
        match (succeeded, pending.len()) {
            (true, 1..) => VerifyStep::Run(pending),
            (false, count @ 1..) => VerifyStep::Skipped(count),
            (false, 0) if requested > 0 => VerifyStep::Skipped(requested),
            _ => VerifyStep::Nothing,
        }
    }
}

fn status_name(status: CheckStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Compiler/test diagnostic lines when the output has any, otherwise the clipped output.
fn diagnostics(text: &str) -> String {
    // Promote a complete assertion block within the existing diagnostic budget; the retained
    // check log still has the original ordering. Don't assign expected/actual to Rust operands.
    let mismatch = assertion_block(text);
    let room = DIAGNOSTIC_BYTES - mismatch.as_ref().map_or(0, |range| range.len());
    let mut collector = crate::tools::code::diagnostics::Collector::new(room);
    if let Some(range) = &mismatch {
        collector.feed(&text.as_bytes()[..range.start]);
        collector.feed(&text.as_bytes()[range.end..]);
    } else {
        collector.feed(text.as_bytes());
    }
    collector.finish();
    let (kept, _, overflow) = collector.kept();
    if kept.is_empty() && mismatch.is_none() {
        let text = text.trim();
        if text.len() <= DIAGNOSTIC_BYTES {
            return text.to_owned();
        }
        // The shared middle clip adds its omission notice outside the payload allowance.
        let mut clipped = crate::agent::safety::guard::clip_middle(text, DIAGNOSTIC_BYTES - 200);
        clipped.truncate(clipped.floor_char_boundary(DIAGNOSTIC_BYTES.min(clipped.len())));
        return clipped;
    }
    let mut result = format!("{}{kept}", mismatch.map_or("", |range| &text[range]));
    let note = format!("({overflow} more diagnostic lines not shown)");
    if overflow > 0 && result.len() + note.len() <= DIAGNOSTIC_BYTES {
        result.push_str(&note);
    }
    result.trim_end().to_owned()
}

fn assertion_block(text: &str) -> Option<std::ops::Range<usize>> {
    let mut lines = text.split_inclusive('\n').peekable();
    let mut offset = 0;
    let mut panic = None;
    while let Some(line) = lines.next() {
        let start = offset;
        offset += line.len();
        if line.starts_with("thread '") && line.contains(" panicked at ") {
            panic = Some(start);
            continue;
        }
        let rust = line.starts_with("assertion `left == right` failed")
            && lines
                .peek()
                .is_some_and(|left| left.trim_start().starts_with("left: "));
        if rust {
            offset += lines.next()?.len();
            if lines
                .peek()
                .is_some_and(|right| right.trim_start().starts_with("right: "))
            {
                offset += lines.next()?.len();
                let range = panic.take().unwrap_or(start)..offset;
                if range.len() <= 480 && text[range.clone()].ends_with('\n') {
                    return Some(range);
                }
            }
        } else if let Some(detail) = line.strip_prefix("E   ")
            && detail
                .trim_start()
                .strip_prefix("AssertionError: ")
                .unwrap_or(detail.trim_start())
                .starts_with("assert ")
            && detail.contains(" == ")
        {
            while lines.peek().is_some_and(|line| line.starts_with("E   ")) {
                offset += lines.next()?.len();
            }
            if lines.peek().is_some_and(|line| line.trim().is_empty()) {
                offset += lines.next()?.len();
            }
            if lines
                .peek()
                .is_some_and(|line| line.trim_end().ends_with(": AssertionError"))
            {
                offset += lines.next()?.len();
            }
            let range = start..offset;
            if range.len() <= 480 && text[range.clone()].ends_with('\n') {
                return Some(range);
            }
        }
        panic = None;
    }
    None
}

/// Preserve the native mutation's outcome and effects: verification failure is not refusal.
pub(in crate::agent) fn attach_post_mutation_verify(
    output: &mut ToolOutput,
    tool: &str,
    verify: ToolOutput,
) {
    crate::tools::surface::outcome::append_text(
        output,
        &format!(
            "\n\n[verify after this response's edits; the {tool} remains applied]\n{}",
            verify.text
        ),
    );
    if !output.data.as_ref().is_some_and(Value::is_object) {
        output.data = Some(json!({format!("{tool}_result"):output.data.take()}));
    }
    output.data.as_mut().expect("object mutation result")[format!("post_{tool}_verify")] =
        json!({"is_error":verify.is_error,"text":verify.text,"data":verify.data});
}

pub(in crate::agent) fn post_mutation_verify(output: &ToolOutput) -> Option<&Value> {
    let data = output.data.as_ref()?;
    data.get("post_edit_verify")
        .or_else(|| data.get("post_write_verify"))
}

impl Agent<'_> {
    /// Run a settled batch's requested checks through the `verify` owner, so approvals, the
    /// sandbox and the evidence ledger are those of a `verify` call. Shell checks run first: an
    /// opaque command advances the effect revision, and the test passes reported after it stay
    /// current at the revision of this receipt.
    pub(in crate::agent) fn run_requested_checks(
        &mut self,
        requested: Requested,
        ui: &mut dyn Ui,
    ) -> ToolOutput {
        let mut outputs: Vec<ToolOutput> = requested
            .acceptance
            .iter()
            .map(|(check, path)| {
                self.register_acceptance_for_path(
                    &json!({ "acceptance": check }),
                    path.as_deref(),
                    ui,
                )
            })
            .collect();
        if !requested.targets.is_empty() {
            // Each edit already passed verify_targets' per-call limit. Resolve their union
            // atomically, without serializing it as one (possibly oversized) public call.
            outputs.push(self.run_verify_selection(&json!({}), Some(&requested.targets), ui));
        }
        if outputs.len() == 1 {
            return outputs.remove(0);
        }
        let results: Vec<Value> = outputs
            .iter()
            .filter_map(|output| output.data.as_ref()?["results"].as_array())
            .flatten()
            .cloned()
            .collect();
        ToolOutput {
            text: outputs
                .iter()
                .map(|output| output.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
            is_error: outputs.iter().any(|output| output.is_error),
            data: Some(json!({"revision":self.step_checks.revision(),"results":results})),
            execution: Default::default(),
        }
    }

    pub(in crate::agent) fn verify_tool(&mut self, args: &Value, ui: &mut dyn Ui) -> ToolOutput {
        let invalid_plan = |message| ToolOutput {
            data: Some(json!({"call_form":{"kind":"invalid_arguments","executed":false}})),
            ..ToolOutput::err(message)
        };
        if let Some(plan) = args.get("plan") {
            match plan.as_bool() {
                Some(true) => {
                    let has_other_args = args
                        .as_object()
                        .is_some_and(|map| map.iter().any(|(k, v)| k != "plan" && !v.is_null()));
                    if has_other_args {
                        return invalid_plan(
                            r#"plan cannot be combined with other arguments. To inspect only, call verify with {"plan":true}. To run checks, omit plan in a separate call."#,
                        );
                    }
                    return self.verification_plan();
                }
                Some(false) => {}
                None => return invalid_plan("plan must be a boolean"),
            }
        }
        if args.get("acceptance").is_some_and(|v| !v.is_null()) {
            return self.register_acceptance(args, ui);
        }
        let predictions = self.config.experimental.check_predictions;
        if predictions
            && let Some(expect) = args.get("expect").filter(|value| !value.is_null())
            && !matches!(expect.as_str(), Some("pass" | "fail"))
        {
            return ToolOutput::err("expect must be \"pass\" or \"fail\"");
        }
        if args.get("repro").is_none_or(Value::is_null) && args.get("command").is_some() {
            return ToolOutput::err(
                "verify takes no top-level `command`. To register a bug reproduction, call verify with repro: {\"name\": \"<short-name>\", \"command\": \"<shell command>\"}; the command must exit non-zero while the bug is present and zero once fixed. To run tests, list them in targets.",
            );
        }
        let targets = match requested_targets(args) {
            Ok(targets) => targets,
            Err(error) => return ToolOutput::err(error),
        };
        self.run_verify_selection(args, targets.as_deref(), ui)
    }

    fn run_verify_selection(
        &mut self,
        args: &Value,
        targets: Option<&[String]>,
        ui: &mut dyn Ui,
    ) -> ToolOutput {
        let predictions = self.config.experimental.check_predictions;
        self.refresh_check_inputs();
        let failed_only = targets.into_iter().flatten().any(|target| target == FAILED);
        let repro = match requested_repro(args) {
            Some(Err(error)) => return ToolOutput::err(error),
            Some(Ok(check)) => Some(check),
            None => None,
        };
        if repro.is_some() && failed_only {
            return ToolOutput::err(
                "repro cannot be combined with `failed`: register and run it first, then name it or `failed` in targets to rerun it",
            );
        }
        let mut candidates = self.current_focused_checks();
        self.step_checks
            .include_failed_checks(self.workspace.root(), &mut candidates);
        // Resolve the entire selection before running checks or registering a reproduction.
        let mut names = match targets {
            None => None,
            Some([]) if repro.is_none() => None,
            Some(targets) if failed_only && targets.iter().all(|target| target == FAILED) => None,
            Some(targets) => {
                let existing = candidates.len();
                match self.resolve_targets(targets, &mut candidates, repro.as_ref()) {
                    Ok(names) => Some(names),
                    Err(refusal) => {
                        // Generated candidates belong only to this rejected selection. Their
                        // display names are not necessarily valid inputs on a subsequent call.
                        return self.target_selection_refusal(
                            refusal,
                            &candidates[..existing],
                            args["expect"].as_str().filter(|_| predictions),
                            repro.is_some(),
                        );
                    }
                }
            }
        };
        // A registered reproduction runs with the rest of the gate's selection once the turn has
        // changes, so one call reports every applicable check instead of prompting a second plain
        // `verify` for the ones still lacking a pass. Before any change it runs alone as a baseline.
        let explicit_names = names.is_some();
        let changed =
            self.step_checks.mutations > 0 || self.step_checks.has_uncheckpointed_operations();
        let mut registered = None;
        // A reproduction registered for the first time before any change is expected to fail: that
        // first failure is what makes it a reproduction, so it does not make the call an error.
        let mut expected_failure: Option<String> = None;
        if let Some(check) = repro {
            let fresh = !self.step_checks.evidence.is_repro(&check.command);
            if let Err(error) = self.register_repro(&check, &mut candidates) {
                return ToolOutput::err(error);
            }
            names.get_or_insert_with(Vec::new).push(check.name.clone());
            if fresh && !changed {
                expected_failure = Some(check.name.clone());
            }
            registered = Some(check.name);
        }
        if registered.is_some() && changed && !explicit_names {
            names = None;
        }
        let note = |text: String| self.check_receipt(ToolOutput::ok(text), &candidates);
        if candidates.is_empty() {
            return note("No focused check applies; nothing ran; this is not a pass. If an existing test covers the change, name it in targets. For a standalone artifact without a test suite, use acceptance: {name, command} to register and run one focused format/constraint check, or disclose the verification gap if no meaningful check is available. Do not repeat an unchanged verify or search for unrelated tests; reuse passing evidence only while its inputs and criteria are unchanged.".into());
        }
        let mut selected = candidates.clone();
        if let Some(names) = &names {
            selected.retain(|check| names.contains(&check.name));
        }
        // Opaque helpers can advance the effect revision. Keep ordinary passes current.
        selected.sort_by_key(|check| !self.model_check(&check.command));
        if failed_only {
            selected.retain(|check| {
                self.step_checks
                    .evidence
                    .needs_failure_rerun(&check.command)
            });
            if selected.is_empty() {
                return note(format!(
                    "No matching code failures to rerun; nothing run. Checks: {}",
                    listed_check_names(&candidates)
                ));
            }
        }
        // The gate runs nothing before the first change; an explicit subset is a baseline request.
        if !changed && names.is_none() && !failed_only {
            return note(format!(
                "No changes yet, so the completion gate runs nothing. Checks that would apply now: {}. Name them in targets to run a baseline.",
                listed_check_names(&candidates)
            ));
        }

        let mut results = Vec::new();
        let mut text = Vec::new();
        let mut counts = TestCounts::default();
        let mut unverified = 0;
        let mut all_passed = true;
        let mut cancelled = false;
        let mut refused = None;
        let mut unexpected_failure = false;
        let mut code_failed = false;
        let mut grouped = std::collections::VecDeque::new();
        let mut showed_failure_source = false;
        for (index, check) in selected.iter().enumerate() {
            // The reproduction just registered always executes; other checks may reuse passes.
            let reused = grouped.is_empty()
                && names.is_none()
                && !failed_only
                && registered.as_ref() != Some(&check.name)
                && self.reuse_check(check);
            let (status, output) = if grouped.is_empty() && self.interrupt.load(Ordering::SeqCst) {
                self.step_checks.evidence.observe(
                    &check.command,
                    &format!("focused-check:{}", check.name),
                    CheckStatus::Cancelled,
                    self.step_checks.revision(),
                    self.behavioral_check(&check.name),
                );
                cancelled = true;
                (CheckStatus::Cancelled, None)
            } else if reused {
                (CheckStatus::Passed, None)
            } else {
                if grouped.is_empty() {
                    grouped = self.run_check_prefix(
                        &selected[index..],
                        names.is_none() && !failed_only,
                        ui,
                    );
                }
                let output = grouped
                    .pop_front()
                    .unwrap_or_else(|| self.run_focused_check(check, ui));
                // Include the focused runner's declared-input freshness verdict, not only exit facts.
                let status = self
                    .step_checks
                    .evidence
                    .latest_status(&check.command)
                    .unwrap_or(CheckStatus::Unverified);
                cancelled |= status == CheckStatus::Cancelled;
                (status, Some(output))
            };
            let process = output.as_ref().and_then(ToolOutput::process_outcome);
            let ran = process.as_ref().is_some_and(|process| process.started);
            // A refused launch is a gap, not a failed test or prediction. A reused pass
            // still has evidence even though it did not start a new process.
            if status == CheckStatus::Unverified
                || (!ran && !matches!(status, CheckStatus::Passed | CheckStatus::Cancelled))
            {
                unverified += 1;
            } else if status != CheckStatus::Cancelled {
                let totals = result_counts(status, output.as_ref());
                counts.passed += totals.passed;
                counts.failed += totals.failed;
            }
            // Same bookkeeping as a gate pass: a check's most recent non-pass is retained.
            self.step_checks
                .failed_checks
                .retain(|failed| failed.command != check.command);
            let name = status_name(status);
            if reused {
                text.push(format!(
                    "{name}: {} (reused: declared inputs unchanged; not rerun)",
                    check.name
                ));
            } else {
                text.push(format!("{name}: {}\n  $ {}", check.name, check.command));
            }
            let reason = self.step_checks.evidence.unverified_reason(&check.command);
            if let (Some(output), Some(reason)) = (&output, reason) {
                text.push(format!("  {}", unverified_note(output, reason)));
            }
            if status != CheckStatus::Passed {
                self.step_checks.reproduced |= status == CheckStatus::CodeFailed;
                code_failed |= status == CheckStatus::CodeFailed;
                all_passed = false;
                // The newly registered reproduction's first code failure is its expected outcome.
                if expected_failure.as_ref() != Some(&check.name)
                    || status != CheckStatus::CodeFailed
                {
                    unexpected_failure = true;
                }
                self.step_checks.failed_checks.push(check.clone());
                if let Some(output) = &output {
                    if let Some(hint) = super::checks::check_recovery(status, check, output) {
                        text.push(format!("  {hint}"));
                    }
                    if let Some(problem) =
                        crate::agent::verify::verification::environment_problem(check, &output.text)
                    {
                        text.push(format!("  {problem}"));
                    }
                    text.push(diagnostics(&output.text));
                    if status == CheckStatus::CodeFailed
                        && !showed_failure_source
                        && let Some(source) =
                            self.command_failure_source(output, &check.command, ui)
                    {
                        text.push(source);
                        showed_failure_source = true;
                    }
                }
            }
            let mut result = json!({"name":check.name,"command":check.command,"status":name,"reused":reused,"ran":ran,"evidence_ref":self.step_checks.evidence.evidence_ref(&check.command)});
            if let Some(process) = process {
                result["process"] = json!(process);
            }
            if let Some(reason) = reason {
                result["reason"] = json!(reason);
            }
            if test_targets::exit_status_target(&check.name) {
                result["evidence"] = json!("exit_status_only");
            }
            result["observed_revision"] =
                json!(self.step_checks.evidence.observed_revision(&check.command));
            if self.step_checks.evidence.is_repro(&check.command) {
                // A reproduction that passes before any change does not show the bug (often
                // inverted exit logic). Registering it would make the final gate rerun a command
                // that fails once the code is fixed, so it is withdrawn and the call says why.
                if registered.as_ref() == Some(&check.name)
                    && !changed
                    && status == CheckStatus::Passed
                {
                    self.step_checks.evidence.withdraw_repro(&check.command);
                    candidates.retain(|candidate| candidate.command != check.command);
                    result["registration"] = json!("refused");
                    refused = Some(format!(
                        "Not registered: {} passed before any change, so it does not reproduce the bug. A reproduction must exit non-zero while the bug is present and zero once fixed; check its exit logic (for example an inverted assertion or a misplaced `||`/`&&`), then register a corrected command.",
                        check.name
                    ));
                } else {
                    let state = self
                        .step_checks
                        .evidence
                        .repro_state(&check.command, self.step_checks.revision());
                    text.push(format!("  reproduction: {}", state.describe()));
                    result["reproduction"] = json!(state.as_str());
                    if status == CheckStatus::Passed && state == ReproState::NotShownToReproduce {
                        text.push("  Post-fix check passed; pre-fix failure was not observed. Rereads or unchanged reruns cannot recover that history. Do not undo the fix to manufacture credit. Report the gap if fail-then-pass proof is required; otherwise finish once remaining acceptance checks pass.".into());
                    }
                }
            }
            if expected_failure.as_ref() == Some(&check.name) && status == CheckStatus::CodeFailed {
                result["registration"] = json!("failed_as_expected");
            }
            results.push(result);
        }
        self.step_checks.failed = !self.step_checks.failed_checks.is_empty();
        self.publish_edit_loop_results(ui, Some(&results));
        let limits = self.turn_coverage_limits();
        text.insert(
            0,
            format!(
                "Verify: Passed {}, Failed {}{}{}",
                counts.passed,
                counts.failed,
                if unverified > 0 {
                    format!(", Unverified {unverified} check(s)")
                } else {
                    String::new()
                },
                if cancelled {
                    " (cancelled before every check ran)"
                } else {
                    ""
                }
            ),
        );
        if selected
            .iter()
            .any(|check| test_targets::exit_status_target(&check.name))
        {
            text.push("A plain script is judged only by its exit status; it asserts only what it checks itself.".into());
        }
        if let Some(refused) = &refused {
            text.push(refused.clone());
        } else if !all_passed {
            text.push(if let Some(name) = expected_failure.as_deref().filter(|_| !unexpected_failure) {
                format!("Reproduction {name} failed as expected before any change: it reproduces the bug and is now registered. Fix the code, then rerun it by name or with targets [\"failed\"]; the final gate reruns it.")
            } else if unverified == selected.len() {
                "No check failure was established; address the verification gaps above before rerunning.".into()
            } else if !code_failed {
                "No code failure was established. Inspect the reported cause and any partial effects; if a retry is appropriate and authorized, select the check by name, not `failed`.".into()
            } else if registered.is_some() && selected.len() == 1 {
                "Reproduction registered. Fix the code, then rerun it by name or with targets [\"failed\"]; the final gate reruns it.".into()
            } else {
                "Repair confirmed code failures (pass verify: [\"failed\"] on the repairing edit, or rerun verify with targets [\"failed\"]). Environment, permission and timeout results are not code defects.".into()
            });
        }
        if !limits.is_empty() {
            text.push(format!("Coverage gaps: {}", limits.join("; ")));
        }
        let inconclusive = cancelled || (unverified > 0 && counts.failed == 0);
        let prediction = prediction(predictions, args, all_passed, inconclusive);
        if let Some(prediction) = &prediction
            && prediction["matched"] == false
        {
            text.push(format!(
                "Prediction mismatch: expected {}, observed {}. The model of the code that produced this prediction is wrong somewhere; find where before the next edit.",
                prediction["expected"].as_str().unwrap_or_default(),
                prediction["observed"].as_str().unwrap_or_default()
            ));
        }
        let mut data = json!({"revision":self.step_checks.revision(),"counts":{"passed":counts.passed,"failed":counts.failed,"unverified":unverified},"results":results,"coverage_limits":limits});
        if let Some(prediction) = prediction {
            data["prediction"] = prediction;
        }
        self.check_receipt(
            ToolOutput {
                execution: Default::default(),
                data: Some(data),
                text: text.join("\n"),
                is_error: unexpected_failure || refused.is_some(),
            },
            &candidates,
        )
    }

    fn target_selection_refusal(
        &self,
        refusal: TargetSelectionRefusal<'_>,
        available: &[FocusedCheck],
        expect: Option<&str>,
        registering_repro: bool,
    ) -> ToolOutput {
        let reasons = refusal
            .unresolved
            .iter()
            .map(|(target, reason)| format!("{}: {reason}", json!(target)))
            .collect::<Vec<_>>()
            .join("; ");
        let mut text =
            format!("not run: {reasons}\nNo checks ran; the entire target selection was refused.");
        let mut data = json!({
            "revision": self.step_checks.revision(),
            "results": [],
            "recognized_targets": refusal.recognized.iter()
                .map(|(target, check)| json!({"target":target,"check":check}))
                .collect::<Vec<_>>(),
            "unresolved_targets": refusal.unresolved.iter()
                .map(|(target, reason)| json!({"target":target,"reason":reason}))
                .collect::<Vec<_>>(),
        });
        if !refusal.recognized.is_empty() {
            let targets = refusal
                .recognized
                .iter()
                .map(|(target, _)| *target)
                .collect::<Vec<_>>();
            text.push_str(&format!(
                "\nRecognized requested targets: {}.",
                json!(targets)
            ));
            if !registering_repro {
                if targets.len() > MAX_VERIFY_TARGETS {
                    text.push_str(&format!(
                        "\nThe recognized selection exceeds verify's {MAX_VERIFY_TARGETS}-target limit per call."
                    ));
                } else if refusal.recognized.iter().any(|(_, check)| check.is_some()) {
                    let mut retry = json!({"targets":targets});
                    if let Some(expect) = expect {
                        retry["expect"] = json!(expect);
                    }
                    text.push_str(&format!(
                        "\nTo run only the recognized selection, retry verify with: {retry}"
                    ));
                    data["retry_args"] = retry;
                } else {
                    text.push_str("\nRetrying with only `failed` would broaden the selection to all retained code failures; correct the unresolved targets instead.");
                }
            }
        }
        if registering_repro {
            text.push_str("\nNo reproduction was registered. Correct the targets before retrying registration.");
        }
        let names = if available.is_empty() {
            "none apply yet".to_owned()
        } else {
            listed_check_names(available)
        };
        text.push_str(&format!("\nCheck names: {names}"));
        let mut output = ToolOutput::err(text);
        output.data = Some(data);
        self.check_receipt(output, available)
    }

    /// Resolve every requested entry, retaining the input spelling alongside the check name.
    /// Retrying a file target must use its original input, not the generated check's label.
    fn resolve_targets<'a>(
        &self,
        targets: &'a [String],
        candidates: &mut Vec<FocusedCheck>,
        repro: Option<&FocusedCheck>,
    ) -> Result<Vec<String>, TargetSelectionRefusal<'a>> {
        let python = self.check_python();
        let mut recognized = Vec::new();
        let mut unresolved = Vec::new();
        for target in targets {
            let result = if target == FAILED {
                Ok(None)
            } else {
                self.resolve_target(target, &python, candidates, repro)
                    .map(Some)
            };
            match result {
                Ok(check) => recognized.push((target.as_str(), check)),
                Err(reason) => unresolved.push((target.as_str(), reason)),
            }
        }
        if unresolved.is_empty() {
            Ok(recognized
                .into_iter()
                .filter_map(|(_, check)| check)
                .collect())
        } else {
            Err(TargetSelectionRefusal {
                recognized,
                unresolved,
            })
        }
    }

    /// Map an entry to an exact or prefixed check name, else add the generated test/project
    /// check to the local selection (reusing a candidate with the same command).
    fn resolve_target(
        &self,
        name: &str,
        python: &Path,
        candidates: &mut Vec<FocusedCheck>,
        repro: Option<&FocusedCheck>,
    ) -> Result<String, String> {
        let known = |name: &str| {
            candidates.iter().any(|check| check.name == name)
                || repro.is_some_and(|check| check.name == name)
        };
        if known(name) {
            return Ok(name.to_owned());
        }
        for prefix in [REPRO_PREFIX, ACCEPTANCE_PREFIX] {
            if let Some(bare) = name.strip_prefix(prefix.trim_end()) {
                let label = format!("{prefix}{}", bare.trim());
                return known(&label).then_some(label).ok_or_else(|| format!("no current check named `{name}`; helpers are turn-scoped. Inspect verify with plan: true or register the intended helper with name and command"));
            }
        }
        let repro_name = format!("{REPRO_PREFIX}{name}");
        let acceptance = format!("{ACCEPTANCE_PREFIX}{name}");
        match (known(&repro_name), known(&acceptance)) {
            (true, true) => {
                return Err(format!(
                    "ambiguous helper: specify `{repro_name}` or `{acceptance}`"
                ));
            }
            (true, false) => return Ok(repro_name),
            (false, true) => return Ok(acceptance),
            (false, false) => {}
        }
        if let Some(saved) = self
            .step_checks
            .saved_checks
            .iter()
            .find(|check| check.name == name)
        {
            candidates.push(saved.clone());
            return Ok(saved.name.clone());
        }
        match test_targets::target_check(
            self.workspace.root(),
            python,
            &self.config.verification.python_command,
            name,
        ) {
            Ok(check) => {
                if let Some(existing) = candidates.iter().find(|c| c.command == check.command) {
                    Ok(existing.name.clone())
                } else {
                    let name = check.name.clone();
                    candidates.push(check);
                    Ok(name)
                }
            }
            Err(reason) => {
                let looks_like_shell = name.contains(' ')
                    && [
                        "cargo ", "pytest", "npm ", "pnpm ", "yarn ", "bun ", "go ", "python",
                        "node ", "make ", "sh ", "bash ", "./",
                    ]
                    .iter()
                    .any(|prefix| name.starts_with(prefix));
                if looks_like_shell {
                    Err(format!(
                        "{reason} (looks like a shell command; pass a test file/filter like `path/to/test` or `file::test` in `targets`, or use `repro` / `acceptance` with {{name, command}})"
                    ))
                } else {
                    Err(format!(
                        "not a current check name (helpers are turn-scoped; inspect verify with plan: true). As a file or project target: {reason}"
                    ))
                }
            }
        }
    }

    /// One revision-scoped view of execution and remaining applicable checks. Reporting scope
    /// never runs a check, promotes stale evidence or treats an empty selection as verification.
    fn check_receipt(&self, mut output: ToolOutput, candidates: &[FocusedCheck]) -> ToolOutput {
        const MAX_PENDING: usize = 16;
        const MAX_SUMMARY: usize = 4;
        let revision = self.step_checks.revision();
        let pending: Vec<_> = candidates
            .iter()
            .filter_map(|check| {
                let status = self
                    .step_checks
                    .evidence
                    .current_status(&check.command, revision);
                (status != "passed").then_some((check, status))
            })
            .collect();
        let data = output
            .data
            .get_or_insert_with(|| json!({"revision":revision,"results":[]}));
        if let Some(results) = data["results"].as_array_mut() {
            for result in results {
                if let Some(command) = result["command"].as_str() {
                    result["current_status"] =
                        json!(self.step_checks.evidence.current_status(command, revision));
                }
            }
        }
        data["scope"] = json!({
            "applicable_checks":candidates.len(),
            "pending_checks":pending.iter().take(MAX_PENDING)
                .map(|(check,status)| json!({"name":check.name,"status":status})).collect::<Vec<_>>(),
            "pending_count":pending.len(),
            "omitted_pending_checks":pending.len().saturating_sub(MAX_PENDING),
        });
        let summary_line = if pending.is_empty() {
            (!candidates.is_empty() && data.get("counts").is_some()).then(|| {
                format!(
                    "Focused scope: all {} applicable check(s) have a current pass.",
                    candidates.len()
                )
            })
        } else {
            let summary = pending
                .iter()
                .take(MAX_SUMMARY)
                .map(|(check, _)| {
                    format!(
                        "{} ({})",
                        crate::agent::safety::guard::clip_evidence(&check.name, 80),
                        self.step_checks
                            .evidence
                            .status_detail(&check.command, revision)
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            let omitted = pending.len().saturating_sub(MAX_SUMMARY);
            Some(format!(
                "Focused scope: {} applicable check(s) lack a current pass: {summary}{}.",
                pending.len(),
                if omitted > 0 {
                    format!("; {omitted} more")
                } else {
                    String::new()
                },
            ))
        };
        if let Some(summary_line) = summary_line {
            // Keep the settled verdict next to the execution totals, ahead of long diagnostics.
            let pos = output.text.find('\n').unwrap_or(output.text.len());
            output.text.insert_str(pos, &format!("\n{summary_line}"));
        }
        output
    }

    /// `pre_tool_use` policy a model `bash` call of the same reproduction would meet. A block or
    /// a rewrite refuses the run; reproductions never execute hook-rewritten text.
    pub(in crate::agent) fn repro_hook_refusal(
        &self,
        args: &Value,
        ui: &mut dyn Ui,
    ) -> Option<String> {
        let hooks = self.tool_hooks();
        if !crate::agent::safety::hooks::wanted(hooks, "pre_tool_use") {
            return None;
        }
        let root = self.workspace.root().to_path_buf();
        let interrupt = self.interrupt.as_ref();
        let mut notices = Vec::new();
        let result = crate::agent::safety::hooks::with_heartbeat(ui, || {
            crate::agent::safety::hooks::pre_tool_with(
                hooks,
                &root,
                "bash",
                args,
                interrupt,
                &mut |notice| notices.push(notice.to_owned()),
            )
        });
        for notice in &notices {
            ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                crate::agent::ui::ui_event::EventKind::Hook,
                notice,
            ));
        }
        match result {
            Err(reason) => Some(reason),
            Ok(Some(rewritten)) if &rewritten != args => Some(
                "a pre_tool_use hook rewrote this reproduction; register a command the hook accepts unchanged".into(),
            ),
            Ok(_) => None,
        }
    }

    /// Register (or replace by name) a turn-scoped reproduction and add it to `candidates`.
    /// Commands the gate already selects or that are configured cannot be re-registered: their
    /// existing evidence must not be relabeled as a reproduction.
    fn register_repro(
        &mut self,
        check: &FocusedCheck,
        candidates: &mut Vec<FocusedCheck>,
    ) -> Result<(), String> {
        let evidence = &self.step_checks.evidence;
        if let Some(selected) = candidates.iter().find(|candidate| {
            !evidence.is_repro(&candidate.command)
                && (candidate.name == check.name || candidate.command == check.command)
        }) {
            return Err(format!(
                "{} is already a selected check; name it in targets instead",
                selected.name
            ));
        }
        if self
            .config
            .verification
            .commands
            .iter()
            .any(|configured| configured.command == check.command)
        {
            return Err(
                "that command is a configured verification command; name it in targets instead"
                    .into(),
            );
        }
        if let Some(other) = evidence
            .repros()
            .iter()
            .find(|other| other.command == check.command && other.name != check.name)
        {
            return Err(format!("already registered as {}", other.name));
        }
        let replaced = self
            .step_checks
            .evidence
            .register_repro(check.clone())
            .map_err(|error| {
                format!("{error}. Registered: {}", {
                    let names: Vec<_> = self
                        .step_checks
                        .evidence
                        .repros()
                        .iter()
                        .map(|r| r.name.as_str())
                        .collect();
                    names.join("; ")
                })
            })?;
        if let Some(old) = replaced {
            // A withdrawn reproduction is no longer an obligation of the gate.
            self.step_checks
                .failed_checks
                .retain(|failed| failed.command != old.command);
            self.step_checks.failed = !self.step_checks.failed_checks.is_empty();
            candidates.retain(|candidate| candidate.command != old.command);
        }
        if !candidates
            .iter()
            .any(|candidate| candidate.command == check.command)
        {
            candidates.push(check.clone());
        }
        debug_assert!(self.step_checks.evidence.repros().len() <= MAX_REPROS);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
