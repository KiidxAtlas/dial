//! Explicit, turn-scoped model helper checks reuse the normal verification execution owner.
use super::verification::{CheckStatus, FocusedCheck, unverified_note};
use crate::agent::*;
use crate::runtime::tool_output::ToolOutput;

impl Agent<'_> {
    pub(in crate::agent) fn register_acceptance(
        &mut self,
        args: &Value,
        ui: &mut dyn Ui,
    ) -> ToolOutput {
        self.register_acceptance_for_path(args, None, ui)
    }

    pub(in crate::agent) fn register_acceptance_for_path(
        &mut self,
        args: &Value,
        attached_path: Option<&str>,
        ui: &mut dyn Ui,
    ) -> ToolOutput {
        if ["targets", "repro", "command", "expect"]
            .iter()
            .any(|key| args.get(key).is_some_and(|v| !v.is_null()))
        {
            return ToolOutput::err("acceptance cannot be combined with targets, repro or expect");
        }
        let check = match super::verify_tool::requested_acceptance(&args["acceptance"]) {
            Some(Ok(check)) => check,
            Some(Err(error)) => return ToolOutput::err(error),
            None => return ToolOutput::err("acceptance requires name and command"),
        };
        if self
            .config
            .verification
            .commands
            .iter()
            .any(|prior| prior.command == check.command)
            || self
                .step_checks
                .evidence
                .repros()
                .iter()
                .any(|prior| prior.command == check.command)
        {
            return ToolOutput::err(
                "command already belongs to a configured check or reproduction; run it with targets",
            );
        }
        let mut reused_from = None;
        let check = if let Some(prior) = self
            .step_checks
            .registered_acceptance
            .iter()
            .find(|prior| prior.command == check.command && prior.name != check.name)
            .cloned()
        {
            // A new label must not rerun a current pass: an opaque helper may mutate files.
            if self
                .step_checks
                .evidence
                .current_status(&prior.command, self.step_checks.revision())
                == "passed"
            {
                return ToolOutput::err(format!(
                    "already registered as {}; name it in targets to rerun it",
                    prior.name
                ));
            }
            // Reuse and rerun the existing canonical check rather than returning an unrun error
            // that leaves a prior failure stale after an edit.
            reused_from = Some(check.name);
            prior
        } else {
            check
        };
        let resolved_path = attached_path.and_then(|path| {
            self.workspace
                .resolve_read(path)
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        });
        if let Some(index) = self
            .step_checks
            .registered_acceptance
            .iter()
            .position(|prior| prior.name == check.name)
        {
            let old = &self.step_checks.registered_acceptance[index];
            if old.command != check.command {
                self.step_checks
                    .failed_checks
                    .retain(|failed| failed.command != old.command);
                self.step_checks
                    .registered_acceptance_paths
                    .remove(&old.command);
                self.step_checks.failed = !self.step_checks.failed_checks.is_empty();
            }
            self.step_checks.registered_acceptance[index] = check.clone();
        } else {
            if self.step_checks.registered_acceptance.len() >= 12 {
                return ToolOutput::err("at most 12 acceptance helpers can be registered per turn");
            }
            self.step_checks.registered_acceptance.push(check.clone());
        }
        if let Some(path) = &resolved_path {
            if reused_from.is_some() {
                self.step_checks
                    .registered_acceptance_paths
                    .entry(check.command.clone())
                    .or_insert_with(|| path.clone());
            } else {
                self.step_checks
                    .registered_acceptance_paths
                    .insert(check.command.clone(), path.clone());
            }
        }
        // An explicit registration always returns the complete diagnostic.
        self.step_checks.registered_failures.clear();
        let mut output = self.run_registered_checks(std::slice::from_ref(&check), ui, true);
        if let Some(requested_name) = reused_from {
            output.text = format!(
                "Reused already-registered check `{}` for this command (requested `{requested_name}`).\n{}",
                check.name, output.text
            );
        }
        // When a replacement helper attached to the same file passes, retire earlier failed
        // model-registered helpers attached to that exact file so stale names cannot keep the
        // turn stuck as incomplete. Configured checks and repros are never retired here.
        if !output.is_error
            && let Some(path) = &resolved_path
        {
            let superseded: Vec<String> = self
                .step_checks
                .registered_acceptance
                .iter()
                .filter(|prior| {
                    prior.command != check.command
                        && self
                            .step_checks
                            .registered_acceptance_paths
                            .get(&prior.command)
                            == Some(path)
                })
                .map(|prior| prior.command.clone())
                .collect();
            if !superseded.is_empty() {
                self.step_checks
                    .registered_acceptance
                    .retain(|prior| !superseded.contains(&prior.command));
                self.step_checks
                    .failed_checks
                    .retain(|failed| !superseded.contains(&failed.command));
                for command in &superseded {
                    self.step_checks.registered_acceptance_paths.remove(command);
                }
                self.step_checks.failed = !self.step_checks.failed_checks.is_empty();
            }
        }
        self.step_checks.registered_checked = Some(self.step_checks.revision());
        output
    }

    /// Offer the exact stale target on the mutation receipt without executing model shell text.
    pub(in crate::agent) fn advise_acceptance_rerun(&self, out: &mut ToolOutput) {
        let checks = &self.step_checks;
        if out.is_error || self.config.verification.auto_registered_checks || !checks.failed {
            return;
        }
        let targets: Vec<_> = checks
            .failed_checks
            .iter()
            .filter(|check| {
                checks
                    .registered_acceptance_paths
                    .get(&check.command)
                    .is_some_and(|path| {
                        out.execution
                            .changed_paths
                            .iter()
                            .any(|changed| changed == Path::new(path))
                    })
                    && checks.evidence.latest_status(&check.command)
                        == Some(CheckStatus::CodeFailed)
                    && checks
                        .evidence
                        .current_status(&check.command, checks.revision())
                        == "stale"
            })
            .take(crate::tools::edit::editing::MAX_VERIFY_TARGETS)
            .map(|check| check.name.as_str())
            .collect();
        if !targets.is_empty() {
            let args = json!({"targets": targets});
            crate::tools::surface::outcome::append_text(
                out,
                &format!(
                    "\n\nEarlier acceptance failed for this artifact. Rerun the original check after repairs: verify {args}"
                ),
            );
        }
    }

    fn run_registered_checks(
        &mut self,
        checks: &[FocusedCheck],
        ui: &mut dyn Ui,
        show_source: bool,
    ) -> ToolOutput {
        let mut results = Vec::new();
        let mut failures = Vec::new();
        let mut diagnostics = Vec::new();
        let mut unverified = Vec::new();
        for check in checks {
            let output = self.run_focused_check(check, ui);
            let status = self.step_checks.evidence.latest_status(&check.command);
            self.step_checks
                .failed_checks
                .retain(|prior| prior.command != check.command);
            let reason = self.step_checks.evidence.unverified_reason(&check.command);
            if status != Some(CheckStatus::Passed) {
                if let Some(hint) =
                    status.and_then(|status| super::checks::check_recovery(status, check, &output))
                {
                    failures.push(hint);
                }
                let diagnostic = crate::agent::safety::guard::clip_evidence(&output.text, 2048);
                let failure = if let Some(reason) = reason {
                    let note = format!("{}: {}", check.name, unverified_note(&output, reason));
                    let failure = format!("{note}\n{diagnostic}");
                    unverified.push(note);
                    failure
                } else {
                    format!("{}: {diagnostic}", check.name)
                };
                failures.push(failure);
                if show_source
                    && status == Some(CheckStatus::CodeFailed)
                    && let Some(source) = self.command_failure_source(&output, &check.command, ui)
                {
                    failures.push(source);
                }
                diagnostics.push((
                    check.clone(),
                    status.unwrap_or(CheckStatus::Unverified),
                    match reason {
                        Some(reason) => format!("{reason}\n{diagnostic}"),
                        None => diagnostic,
                    },
                ));
                self.step_checks.failed_checks.push(check.clone());
            }
            let mut result = json!({"name":check.name,"command":check.command,"origin":"model_registered",
                "status":status,"ran":output.process_outcome().is_some_and(|process| process.started),
                "reused":false,"process":output.execution.process,
                "evidence_ref":self.step_checks.evidence.evidence_ref(&check.command)});
            if let Some(reason) = reason {
                result["reason"] = json!(reason);
            }
            results.push(result);
        }
        self.step_checks.failed = !self.step_checks.failed_checks.is_empty();
        let repeated =
            !diagnostics.is_empty() && diagnostics == self.step_checks.registered_failures;
        let unverified_only = !unverified.is_empty() && unverified.len() == diagnostics.len();
        self.step_checks.registered_failures = diagnostics;
        ToolOutput {
            text: if failures.is_empty() {
                "Registered helper checks passed on this revision. Reuse this result until inputs or acceptance criteria change; further tests need a concrete uncovered case. This is not proof of task-supplied acceptance.".into()
            } else if repeated {
                let verdict = if unverified_only {
                    "are still unverified"
                } else if unverified.is_empty() {
                    "still fail"
                } else {
                    "still did not all pass"
                };
                let reasons = if unverified.is_empty() {
                    String::new()
                } else {
                    format!("\n{}", unverified.join("\n"))
                };
                format!(
                    "Registered helper checks {verdict} with unchanged diagnostics: {}. Checks ran again; current statuses, process outcomes and retained log references are in results. The earlier diagnostic remains available; successful completion is still blocked.{reasons}",
                    self.step_checks
                        .registered_failures
                        .iter()
                        .map(|(check, _, _)| check.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            } else {
                let verdict = if unverified_only {
                    "did not earn verification credit"
                } else if unverified.is_empty() {
                    "failed"
                } else {
                    "did not all pass"
                };
                format!(
                    "Registered helper checks {verdict}:\n{}\nIf the helper contradicts earlier passing evidence, minimize the helper and artifact before rewriting the implementation.",
                    failures.join("\n")
                )
            },
            data: Some(
                json!({"results":results,"origin":"model_registered","diagnostics_repeated":repeated}),
            ),
            is_error: !failures.is_empty(),
            execution: Default::default(),
        }
    }

    /// Once after a settled mutation batch, not once per write or model round. Checks execute
    /// through normal approval/cancellation; their own effects are included before stamping.
    pub(in crate::agent) fn auto_registered_checks(
        &mut self,
        ui: &mut dyn Ui,
    ) -> Option<ToolOutput> {
        if !self.config.verification.auto_registered_checks
            || self.plan_mode
            || self.step_checks.registered_acceptance.is_empty()
            || self.step_checks.registered_checked == Some(self.step_checks.revision())
            || self.interrupt.load(Ordering::SeqCst)
        {
            return None;
        }
        let checks = self.step_checks.registered_acceptance.clone();
        let output = self.run_registered_checks(&checks, ui, false);
        self.step_checks.registered_checked = Some(self.step_checks.revision());
        Some(output)
    }
}

#[cfg(test)]
mod tests;
