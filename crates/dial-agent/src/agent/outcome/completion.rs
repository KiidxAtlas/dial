//! Shared candidate reconciliation against observed work, with bounded durable recovery.
use serde_json::{Value, json};

pub use crate::runtime::Phase as TurnOutcome;

// One Stop Checkpoint nudge plus at most one earned retry when measurable progress was made;
// beyond that, exit with Incomplete instead of grinding turns.
const MAX_COMPLETION_NUDGES: u64 = 2;

pub struct Finish {
    pub outcome: TurnOutcome,
    pub text: String,
    pub summary: String,
    pub question: Option<String>,
    pub options: Vec<String>,
}

impl Finish {
    pub fn parse(args: &Value) -> Result<Self, String> {
        let outcome = match args["outcome"].as_str() {
            Some("completed") => TurnOutcome::Completed,
            Some("blocked") => TurnOutcome::Blocked,
            Some("answered") => TurnOutcome::Answered,
            Some("needs_input") => TurnOutcome::NeedsInput,
            _ => {
                return Err(
                    "finish outcome must be completed, answered, blocked or needs_input".into(),
                );
            }
        };
        let summary = args["summary"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 8192)
            .ok_or("finish requires a nonempty summary of at most 8192 bytes")?
            .to_owned();
        let options = if outcome == TurnOutcome::NeedsInput {
            match args.get("options").filter(|value| !value.is_null()) {
                None => Vec::new(),
                Some(Value::Array(values)) if (1..=8).contains(&values.len()) => values
                    .iter()
                    .map(|value| {
                        value
                            .as_str()
                            .map(str::trim)
                            .filter(|option| !option.is_empty() && option.len() <= 512)
                            .map(str::to_owned)
                            .ok_or(
                                "needs_input options must be nonempty strings of at most 512 bytes",
                            )
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                Some(Value::Array(_)) => {
                    return Err("needs_input options must contain between 1 and 8 choices".into());
                }
                Some(_) => return Err("needs_input options must be an array of strings".into()),
            }
        } else {
            if args.get("options").is_some_and(|value| !value.is_null()) {
                return Err("options are only valid with outcome=needs_input".into());
            }
            Vec::new()
        };
        let question = if matches!(outcome, TurnOutcome::Completed | TurnOutcome::Answered) {
            None
        } else {
            let explicit = args["reason"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 8192)
                .map(str::to_owned);
            match explicit {
                Some(reason) => Some(reason),
                None if outcome == TurnOutcome::NeedsInput && !options.is_empty() => {
                    Some(summary.clone())
                }
                None => {
                    return Err("blocked/needs_input requires reason: the concrete missing prerequisite or question for the user".into());
                }
            }
        };
        let text = if let Some(reason) = &question {
            let label = if outcome == TurnOutcome::Blocked {
                "Blocked"
            } else {
                "Needs input"
            };
            if reason == &summary {
                format!("{label}: {summary}")
            } else {
                format!("{label}: {summary}\n\n{reason}")
            }
        } else {
            summary.clone()
        };
        Ok(Self {
            outcome,
            text,
            summary,
            question,
            options,
        })
    }
}

// Providers reject top-level schema composition. Keep conditional requirements
// in the description and enforce them in Finish::parse instead.
pub fn schema() -> Value {
    json!({"type":"function","function":{
        "name":"finish",
        "description":"Call last with outcome and nonempty summary (reply), or reply directly. completed: work done, jobs settled, required evidence observed. answered: information only. blocked: state missing prerequisite in reason. needs_input: ask question in reason; optionally give 1–8 options.",
        "parameters":{"type":"object","properties":{
            "outcome":{"type":"string","enum":["completed","answered","blocked","needs_input"]},
            "summary":{"type":"string","minLength":1,"maxLength":8192,"description":"The user-facing reply itself: give the answer, or the result and how it was checked. Keep routine reports to a sentence or two, not a step recap."},
            "reason":{"type":"string","minLength":1,"maxLength":8192,"description":"Required for blocked (missing prerequisite) and needs_input (question for the user)."},
            "options":{"type":"array","items":{"type":"string","minLength":1,"maxLength":512},"minItems":1,"maxItems":8}
        },"required":["outcome","summary"],"additionalProperties":false}
    }})
}

/// A candidate is reconciled with controller observations before either delivery surface ends.
pub(in crate::agent) enum Decision {
    Accept(TurnOutcome),
    Continue(String),
    Incomplete(String),
}

/// Keep the requested-run gap and stale model-registered helper failures distinct: neither is a
/// fresh failure of a task-supplied check, so each gets one recovery nudge before stopping.
#[derive(Debug)]
pub(in crate::agent) enum ValidationBlocker {
    Prerequisite(String),
    UnstartedRun(String),
    StaleHelperChecks(String),
}

impl ValidationBlocker {
    pub(in crate::agent) fn into_reason(self) -> String {
        match self {
            Self::Prerequisite(reason)
            | Self::UnstartedRun(reason)
            | Self::StaleHelperChecks(reason) => reason,
        }
    }
}

pub(in crate::agent) const UNCHECKED_AFTER_LAUNCH_GAP: &str = "A validation command exited 127, and the current edits have no passing check. Test the saved artifact through its intended consumer with positive and negative cases (`shell` action=run with check:true or `verify` acceptance). For Python Eval, read the edited file with src = dial.read('path/to/file.py'), test that saved code, then use dial.check('behavior', actual == expected, src) in the same cell. The two-argument form is a local assertion; it does not verify an edited file. A different engine gives only partial coverage; disclose an unavailable consumer.";
pub(in crate::agent) const VALIDATION_NOT_RUN: &str =
    "Tests were not run because the validation runner could not start.";

/// How a completion candidate reached the controller. Only plain replies may pause through the
/// clarification path; explicit calls carry their own outcome.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::agent) enum ReplyChannel {
    /// A `finish` call, a goal completion or a side-question check: the outcome is explicit.
    Explicit,
    /// A plain final reply. `signals` is classified once before any background wait.
    Plain {
        asks_user: bool,
        signals: Option<crate::agent::verify::reply_signals::ReplySignals>,
    },
}

/// Require an observation only for a direct instruction to investigate the current workspace.
/// A failure noun, an explanation request, or a quoted example isn't such an instruction.
/// Ambiguous requests keep the ordinary advisory nudge, not a new delivery obligation.
fn requests_workspace_investigation(instruction: &str) -> bool {
    // A snippet, diagnostic or other supplied context can answer the request without a tool.
    // Only promote a bare imperative, not a request accompanied by an example or quotation.
    if instruction.trim().contains(['`', '"', ':', '\n']) {
        return false;
    }
    let lower = instruction.to_ascii_lowercase();
    let mut words = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty());
    let verb = words.by_ref().find(|word| *word != "please");
    if !matches!(verb, Some("diagnose" | "investigate" | "debug" | "inspect")) {
        return false;
    }
    let mut local = false;
    for word in words {
        if local
            && matches!(
                word,
                "project" | "workspace" | "repo" | "repository" | "codebase"
            )
        {
            return true;
        }
        local = matches!(word, "this" | "current");
    }
    false
}

impl crate::agent::Agent<'_> {
    /// One nudge by default; a smaller set of outstanding work can earn another.
    /// Wording never grants completion, and rebuilding an inner loop cannot reset the budget.
    pub(in crate::agent) fn completion_decision(
        &mut self,
        requested: TurnOutcome,
        channel: ReplyChannel,
        ui: &mut dyn crate::agent::Ui,
    ) -> Decision {
        if self.hermetic || self.plan_mode {
            return match self.validate_completion(ui) {
                Err(reason)
                    if matches!(requested, TurnOutcome::Completed | TurnOutcome::Answered) =>
                {
                    Decision::Incomplete(reason.into_reason())
                }
                _ => Decision::Accept(requested),
            };
        }
        let lean = self.lean_recovery_route();
        let control = self.session.control_state();
        let instruction = control["current_instruction_entry_id"].clone();
        let gate = &control["completion_gate"];
        let nudged = gate["instruction"] == instruction && gate["nudged"] == true;
        let nudges = if nudged {
            gate["nudges"].as_u64().unwrap_or(1)
        } else {
            0
        };
        let delivery = matches!(requested, TurnOutcome::Completed | TurnOutcome::Answered);
        let obligations =
            crate::agent::workflow::task_ledger::TaskLedger::obligations(&self.todo, &control);
        let has_open_steps = obligations.has_open_steps();
        let has_open_deliverables = obligations.has_open_deliverables();
        let externally_blocked = obligations.has_external_blocker();
        let remaining_work = obligations.remaining_work() as u64;
        let actionable = obligations.has_actionable_work();
        let premature_blocked =
            requested == TurnOutcome::Blocked && externally_blocked && actionable;
        // Reconcile binding acceptance before softer advice and before consuming any reminders.
        let validation = if delivery {
            self.validate_completion(ui).err()
        } else {
            None
        };
        let unstarted_run = matches!(validation, Some(ValidationBlocker::UnstartedRun(_)));
        let recoverable_blocker = matches!(
            validation,
            Some(ValidationBlocker::UnstartedRun(_) | ValidationBlocker::StaleHelperChecks(_))
        );
        let mut blocker = validation.map(ValidationBlocker::into_reason);
        let hard_blocker =
            blocker.is_some() && !has_open_steps && !has_open_deliverables && !recoverable_blocker;
        if premature_blocked {
            blocker = Some("A prerequisite is blocked, but required plan work is still open. Continue the independent work; record the concrete prerequisite for any step that also cannot proceed.".into());
        }
        let mut outstanding_checks = None;
        // Missing evidence alone, with no failing check: the gap the model may answer by
        // examining its saved output instead of a recognized check form.
        let mut evidence_gap = false;
        if delivery && blocker.is_none() {
            let gate = self.gate_unverified_edits(!nudged, ui);
            // `blocking` is only ever set together with an unverified check, so the unverified set
            // alone decides whether the gate holds.
            if gate.unverified.is_some() {
                outstanding_checks = gate.unverified;
                let checks = gate.unverified_details.join(", ");
                let lead = match (gate.has_pass, gate.blocking) {
                    (true, true) => format!(
                        "Current edits have a failing applicable check. Still lacking a pass: {checks}. "
                    ),
                    (true, false) => {
                        format!("Current edits still lack passing evidence for: {checks}. ")
                    }
                    (false, _) => {
                        format!("Current edits have no passing applicable check: {checks}. ")
                    }
                };
                blocker = Some(
                    format!("{lead}{}", gate.failures.join("\n"))
                        .trim_end()
                        .to_owned(),
                );
            } else if let Some(reminder) = self.artifact_check_reminder() {
                blocker = Some(reminder.to_owned());
                evidence_gap = true;
            } else if let Some(gap) = self.unattended_verification_gap() {
                blocker = Some(gap.to_owned());
                evidence_gap = true;
            }
        }
        if delivery && let Some(gap) = self.step_checks.visual.type_gap() {
            // Share the instruction-scoped retry budget; generic output examination cannot
            // substitute for delivered pixels, even alongside a workspace check reminder.
            evidence_gap = false;
            blocker = Some(match blocker {
                Some(reason) => format!("{reason}\n{gap}"),
                None => gap,
            });
        }
        // Neither an honest blocker nor an explicit request for input claims investigation.
        let plain_question = matches!(
            channel,
            ReplyChannel::Plain {
                asks_user: true,
                ..
            }
        );
        let prompt = control["current_instruction"].as_str().unwrap_or_default();
        let missing_observation = lean
            && (delivery || plain_question)
            && !self.step_checks.autonomous_continuation
            && self.step_checks.observations == 0
            && !self.interrupt.load(std::sync::atomic::Ordering::SeqCst)
            && crate::learn::task_policy::Kind::classify(prompt)
                != crate::learn::task_policy::Kind::General
            && {
                // Directory availability supplies no task evidence.
                std::fs::read_dir(self.workspace.root())
                    .ok()
                    .is_some_and(|entries| {
                        entries.filter_map(Result::ok).any(|entry| {
                            !matches!(entry.file_name().to_str(), Some(".git" | ".dial" | ".tmp"))
                        })
                    })
            };
        if requested == TurnOutcome::NeedsInput && self.step_checks.observations == 0 {
            self.efficiency_metrics.questions_before_investigation += 1;
        }
        let investigation_only = blocker.is_none() && missing_observation;
        let missing = blocker.or_else(|| missing_observation.then(||
            "No investigation observed. Inspect available workspace evidence; if it cannot answer the question, name what is missing.".to_owned()));
        // Closing-line hints only guide recovery once an independent gap exists. In particular,
        // an explicit finish decision never inspects the summary to invent or clear a blocker.
        let unfinished = matches!(channel, ReplyChannel::Plain { signals: Some(s), .. } if s.unfinished_closing());
        let stopped = self.stop_boundary().is_some();
        let progress = gate["remaining_work"]
            .as_u64()
            .is_some_and(|previous| remaining_work < previous)
            || outstanding_checks.as_ref().is_some_and(|current| {
                gate["outstanding_checks"]
                    .as_array()
                    .is_some_and(|previous| {
                        current.len() < previous.len()
                            && current.iter().all(|name| {
                                previous
                                    .iter()
                                    .any(|item| item.as_str() == Some(name.as_str()))
                            })
                    })
            });
        let earned_retry = nudged
            && nudges < MAX_COMPLETION_NUDGES
            && progress
            && !self.step_checks.effects_unknown
            && !investigation_only;
        if let Some(reason) = &missing
            && ((nudged && !earned_retry)
                || hard_blocker
                || (externally_blocked && !actionable)
                || stopped)
        {
            // Ambiguous work gets advice, not a hard tool requirement. For a direct workspace
            // investigation, neither prose nor a typed finish replaces the missing observation.
            if investigation_only
                && !unfinished
                && !(delivery && requests_workspace_investigation(prompt))
            {
                return self.accept_completion(requested, ui);
            }
            // An evidence-only gap (no failing check) does not discard work whose result the model
            // examined on the current state, once reminded or when no reminder can follow; the
            // completion discloses it.
            if evidence_gap
                && reason == UNCHECKED_AFTER_LAUNCH_GAP
                && self.step_checks.validation_runner_missing
                && (nudged || stopped)
                && !unfinished
            {
                self.step_checks.accepted_evidence_gap = Some(VALIDATION_NOT_RUN.into());
                return self.accept_completion(requested, ui);
            }
            if evidence_gap && (nudged || stopped) && self.step_checks.examined_result() {
                self.step_checks.accepted_evidence_gap = Some(format!(
                    "{} The result was inspected on the final state, but no recognized check passed.",
                    first_sentence(reason.lines().next().unwrap_or_default()).trim_end()
                ));
                return self.accept_completion(requested, ui);
            }
            self.efficiency_metrics.incomplete_stops += 1;
            // Keep historical output only when a different kind of blocker preempts the
            // check gate. A fresh gate decision supersedes the previous check reminder.
            let reminded = control["completion_gate"]["reason"]
                .as_str()
                .filter(|earlier| {
                    outstanding_checks.is_none()
                        && !progress
                        && nudged
                        && !earlier.is_empty()
                        && *earlier != reason
                });
            return Decision::Incomplete(match reminded {
                Some(earlier) => format!("{reason}\nEarlier completion reminder: {earlier}"),
                None => reason.clone(),
            });
        }
        // Spend each heuristic only if we can include it in this round. New evidence (for
        // example a self-confirming check after the first nudge) can expose a different gap.
        let advice = if delivery && !stopped {
            self.completion_advice(prompt)
        } else {
            Vec::new()
        };
        if missing.is_none() && advice.is_empty() {
            return self.accept_completion(requested, ui);
        }
        let shared_gap = missing.is_some();
        if let Some(reason) = &missing {
            let mut control = self.session.control_state();
            control["completion_gate"] = json!({
                "instruction": instruction, "nudged": true, "reason": reason,
                "nudges": nudges + 1, "remaining_work": remaining_work,
                "outstanding_checks": outstanding_checks,
            });
            if let Err(error) = self.session.set_control_state(control) {
                return Decision::Incomplete(format!(
                    "Completion recovery could not be recorded: {error:#}"
                ));
            }
        }
        let reason = missing
            .into_iter()
            .chain(advice)
            .collect::<Vec<_>>()
            .join("\n");
        self.efficiency_metrics.completion_nudges += 1;
        ui.notice(&format!("Completion deferred: {reason}"));
        let wording = if shared_gap && unfinished && !unstarted_run {
            crate::agent::safety::stream_guards::UNEXPECTED_STOP_RETRY
        } else {
            ""
        };
        let next = if shared_gap && !unstarted_run && !premature_blocked {
            "\nContinue permitted work or report a concrete blocker."
        } else {
            ""
        };
        Decision::Continue(format!("{wording}\n[Dial completion] {reason}{next}"))
    }

    /// Optional quality/effect checks that already warranted a retry. Collect them together;
    /// keep their existing per-turn / per-revision caps when a later check exposes new evidence.
    fn completion_advice(&mut self, prompt: &str) -> Vec<String> {
        let mut reasons = Vec::new();
        if !self.step_checks.request_review_noted
            && self.step_checks.effect_epoch() != 0
            && let Some(reason) = crate::agent::verify::requirements::request_review(
                &self.workspace,
                prompt,
                self.modes.launch.unattended,
            )
        {
            self.step_checks.request_review_noted = true;
            reasons.push(reason);
        }
        if self.modes.launch.unattended
            && let Some(command) = self.step_checks.stopped_shell_job.take()
        {
            reasons.push(format!(
                "Dial stopped the background process (`{command}`) when the foreground shell call returned. If it must outlive this run, use `jobs` action=start persist=true name=<name> (without ready) and confirm it serves."
            ));
        }
        if self.modes.launch.unattended
            && !self.step_checks.service_write_noted
            && let Some(command) = self.step_checks.service_write.take()
        {
            self.step_checks.service_write_noted = true;
            reasons.push(format!(
                "This run wrote to a service or repository (`{command}`). Unless the request asks for the test data, remove it and restore the requested state. Then rerun a check with check:true without adding test data; cleanup makes earlier checks stale."
            ));
        }
        if !self.step_checks.caller_interface_noted
            && let Some(reason) = self.caller_interface_gap()
        {
            self.step_checks.caller_interface_noted = true;
            reasons.push(reason);
        }
        if !self.step_checks.performance_noted
            && let Some(reason) = self.performance_gap()
        {
            self.step_checks.performance_noted = true;
            reasons.push(reason);
        }
        if !self.step_checks.reference_tool_noted
            && let Some(reason) = self.reference_tool_gap()
        {
            self.step_checks.reference_tool_noted = true;
            reasons.push(reason);
        }
        if !self.step_checks.unread_input_noted
            && let Some(reason) = self.unread_input_gap()
        {
            self.step_checks.unread_input_noted = true;
            reasons.push(reason);
        }
        // The input-specific instruction already asks for an independent check.
        if !self.config.verification.completion_evidence
            && !self.step_checks.unattended_check_noted
            && (!self.step_checks.unattended_check_hint_sent || !self.can_disclose_check_gap())
            && (self.step_checks.mutations > 0
                || self.step_checks.unread_input_noted
                || (self.modes.launch.unattended && !self.evidence_files().is_empty()))
            && self.unattended_evidence_gap().is_some()
        {
            self.step_checks.unattended_check_noted = true;
            if !self.step_checks.unread_input_noted {
                let target = crate::agent::verify::requirements::output_line(prompt)
                    .map(|line| format!(" at request line {line}"))
                    .unwrap_or_default();
                reasons.push(format!("Verify the saved result{target}. Use one focused test, shell check:true or file-bound Eval with independently derived expectations. Reuse passing checks on unchanged inputs. Report the outcome or concrete blocker."));
            }
        }
        let revision = self.step_checks.revision();
        if self.step_checks.self_confirming_noted_at != Some(revision)
            && self.step_checks.self_confirming_nudges < 2
            && let Some(reason) = self.self_confirming_gap()
        {
            self.step_checks.self_confirming_noted_at = Some(revision);
            self.step_checks.self_confirming_nudges += 1;
            reasons.push(reason);
        }
        reasons
    }

    /// After a reminder, these gaps can be disclosed instead of blocking delivery.
    fn can_disclose_check_gap(&self) -> bool {
        self.step_checks.validation_runner_missing || self.step_checks.examined_result()
    }

    /// Accept `requested`, disclosing what the answer leaves unverified, without mutating todos.
    fn accept_completion(
        &mut self,
        requested: TurnOutcome,
        ui: &mut dyn crate::agent::Ui,
    ) -> Decision {
        if !matches!(requested, TurnOutcome::Completed | TurnOutcome::Answered) {
            return Decision::Accept(requested);
        }
        if let Some(reason) = self.ungrounded_shell_check() {
            self.efficiency_metrics.incomplete_stops += 1;
            return Decision::Incomplete(reason);
        }
        if !self.config.verification.completion_evidence
            && (self.step_checks.unattended_check_hint_sent
                || self.step_checks.unattended_check_noted)
            && self.unattended_evidence_gap().is_some()
        {
            const GAP: &str = "No qualifying check passed on the final state.";
            if !self.can_disclose_check_gap() {
                self.efficiency_metrics.incomplete_stops += 1;
                return Decision::Incomplete(GAP.into());
            }
            self.step_checks.accepted_evidence_gap = Some(GAP.into());
        }
        let gaps: Vec<_> = self
            .disclosed_gaps()
            .into_iter()
            .filter(|gap| !gap.starts_with("Unrelated: "))
            .collect();
        if !gaps.is_empty() {
            ui.notice(&format!(
                "Accepted with disclosed verification gaps:\n{}",
                gaps.join("\n")
            ));
        }
        Decision::Accept(requested)
    }
}

#[cfg(test)]
pub(in crate::agent) use crate::agent::verify::reply_signals::awaiting_input;
pub(in crate::agent) use crate::agent::verify::reply_signals::declared_outcome;

/// Preserve a candidate as unaccepted work alongside the controller's missing prerequisite.
/// This is a terminal report for the user, never feedback injected into another model request,
/// so it states the status first and keeps only the user-relevant part of the reason.
pub(in crate::agent) fn rejected_report(
    candidate: &str,
    reason: &str,
    outcome: crate::agent::TurnOutcome,
) -> String {
    let label = if outcome == crate::agent::TurnOutcome::Blocked {
        "Blocked"
    } else {
        "Incomplete"
    };
    format!("{label}: {}\n\n{}", user_reason(reason), candidate.trim())
}

/// Most characters of the reason a rejected report shows.
const USER_REASON_CHARS: usize = 600;

/// The controller reason without its model-directed recovery instructions: the first sentence of
/// each statement, blocking check names and the first compiler/test error with its location.
/// Repeated reminders and full diagnostics stay in the session record.
fn user_reason(reason: &str) -> String {
    let main = reason
        .split("\nEarlier completion reminder:")
        .next()
        .unwrap_or(reason);
    let mut parts: Vec<String> = Vec::new();
    for line in main.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("Recovery call:") || is_diagnostic(line) {
            continue;
        }
        let line = line.strip_prefix("Cannot complete: ").unwrap_or(line);
        let sentence = first_sentence(line);
        if !parts.iter().any(|part| part == sentence) {
            parts.push(sentence.to_owned());
        }
    }
    let lines: Vec<&str> = reason.lines().map(str::trim).collect();
    let compiler = lines
        .iter()
        .position(|line| line.starts_with("error[") || line.starts_with("error:"));
    // Without a compiler error, the first line a failed check printed after its command.
    let output = || {
        let command = lines.iter().position(|line| line.starts_with("Command:"))?;
        lines[command + 1..]
            .iter()
            .position(|line| !line.is_empty() && !line.starts_with('['))
            .map(|offset| command + 1 + offset)
    };
    if let Some(at) = compiler.or_else(output) {
        let location = lines[at + 1..]
            .iter()
            .take(2)
            .find_map(|line| line.strip_prefix("--> "));
        parts.push(match location {
            Some(location) => format!("First error: {} ({location})", lines[at]),
            None => format!("First error: {}", lines[at]),
        });
    }
    let text = parts.join(" ");
    if text.chars().count() <= USER_REASON_CHARS {
        return text;
    }
    let cut: String = text.chars().take(USER_REASON_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// Compiler and test output lines, which the first-error summary represents.
fn is_diagnostic(line: &str) -> bool {
    line.starts_with("error")
        || line.starts_with("warning")
        || line.starts_with("-->")
        || line.starts_with('|')
        || line.starts_with('[')
        || line.starts_with("Command:")
        || line.starts_with("For more information")
        || line.chars().next().is_some_and(|c| c.is_ascii_digit())
}

/// Text up to and including the first `. ` sentence break, or the whole line.
fn first_sentence(line: &str) -> &str {
    line.find(". ").map_or(line, |end| &line[..=end])
}

#[cfg(test)]
mod tests;
