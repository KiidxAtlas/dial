//! Read-only discovery of the existing verification contract, never evidence of a run.
use super::*;

const MAX_CHECKS: usize = 64;
const MAX_TEXT_ITEMS: usize = 16;

impl Agent<'_> {
    pub(super) fn verification_plan(&self) -> ToolOutput {
        let revision = self.step_checks.revision();
        let paths = self.current_check_paths();
        let skipped = self.current_skipped_check_paths();
        let mut focused = self.current_check_selection(&paths);
        for failed in &self.step_checks.failed_checks {
            if !crate::agent::verify::verification::obsolete_check(self.workspace.root(), failed)
                && !focused
                    .iter()
                    .any(|(check, _)| check.command == failed.command)
            {
                focused.push((failed.clone(), "unresolved_previous_failure"));
            }
        }
        let path_rows = paths
            .iter()
            .take(MAX_CHECKS)
            .map(|path| {
                let boundary = crate::agent::verify::verification::check_path_boundary(
                    self.workspace.root(),
                    path,
                )
                .map(|(kind, path)| json!({"kind":kind,"path":path}));
                json!({"path": path, "checkpoint_skipped":skipped.contains(path.to_string_lossy().as_ref()), "verification_boundary": boundary})
            })
            .collect::<Vec<_>>();
        let plan_limits = self.related_test_plan(&paths).limits;
        let configured = &self.config.verification;
        let coverage = crate::agent::verify::requirements::snapshot(
            configured,
            &self.step_checks.evidence,
            revision,
            &self.step_checks.visual,
        );
        // Include configured checks even before any changed path selects their extension filter.
        // Keep name/command pairs distinct: ambiguous configuration is not a valid mapping.
        let mut checks: Vec<_> = configured
            .commands
            .iter()
            .map(|check| {
                (
                    check.name.as_str(),
                    check.command.as_str(),
                    check.timeout_secs,
                )
            })
            .collect();
        for (check, _) in &focused {
            if !checks
                .iter()
                .any(|(name, command, _)| *name == check.name && *command == check.command)
            {
                checks.push((&check.name, &check.command, check.timeout_secs));
            }
        }
        let rows: Vec<_> = checks
            .iter()
            .take(MAX_CHECKS)
            .map(|(name, command, timeout)| {
                let requirements: Vec<_> = configured
                    .requirements
                    .iter()
                    .filter(|(_, requirement)| requirement.checks.iter().any(|check| check == name))
                    .map(|(id, _)| id.as_str())
                    .collect();
                let reason = focused
                    .iter()
                    .find(|(check, _)| check.name == *name && check.command == *command)
                    .map(|(_, reason)| *reason);
                json!({"name":name,"command":command,"timeout_secs":timeout,
                "selected":reason.is_some(), "selection_reason":reason,
                "recorded_status":self.step_checks.evidence.current_status(command, revision),
                "prior_verdict":self.step_checks.evidence.latest_status(command),
                "observation_revision":self.step_checks.evidence.observed_revision(command),
                "requirements":requirements})
            })
            .collect();
        let mut text = vec![
            "Verification plan: nothing ran; no configuration or evidence was changed.".to_owned(),
            "Command statuses are effect-revision observations, not revalidated input freshness or new verification credit.".to_owned(),
        ];
        if !paths.is_empty() {
            text.push(format!(
                "Checkpoint-tracked paths: {} ({} skipped; symbol consumers not resolved here).",
                paths.len(),
                skipped.len()
            ));
            for row in path_rows.iter().take(MAX_TEXT_ITEMS) {
                text.push(format!(
                    "  {}: {}",
                    plan_label(row["path"].as_str().unwrap_or_default()),
                    row["verification_boundary"]["path"]
                        .as_str()
                        .map_or_else(|| "unknown verification boundary".into(), plan_label)
                ));
            }
            for limit in plan_limits.iter().take(MAX_TEXT_ITEMS) {
                text.push(format!("Selection gap: {}", plan_label(limit)));
            }
        }
        for row in rows.iter().take(MAX_TEXT_ITEMS) {
            let name = row["name"].as_str().unwrap_or_default();
            let status = row["recorded_status"].as_str().unwrap_or_default();
            text.push(format!(
                "Check {}: {status}; {}",
                plan_label(name),
                row["selection_reason"]
                    .as_str()
                    .unwrap_or("configured, not currently selected")
                    .replace('_', " ")
            ));
        }
        if checks.len() > MAX_TEXT_ITEMS {
            text.push(format!(
                "{} additional check(s); structured checks show at most {MAX_CHECKS}.",
                checks.len() - MAX_TEXT_ITEMS
            ));
        }
        if let Some(requirements) = coverage["requirements"].as_array() {
            for requirement in requirements.iter().take(MAX_TEXT_ITEMS) {
                let id = requirement["id"].as_str().unwrap_or_default();
                let names = requirement["checks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|check| check["name"].as_str())
                    .map(plan_label)
                    .collect::<Vec<_>>()
                    .join(", ");
                let deliverables = requirement["deliverables"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .take(MAX_TEXT_ITEMS)
                    .map(plan_label)
                    .collect::<Vec<_>>()
                    .join(", ");
                let omitted = requirement["deliverables"]
                    .as_array()
                    .map_or(0, |ids| ids.len().saturating_sub(MAX_TEXT_ITEMS));
                let suffix = if omitted > 0 {
                    format!("; {omitted} more deliverable(s) in structured requirements")
                } else {
                    String::new()
                };
                text.push(format!(
                    "Requirement {} -> checks [{}]; deliverables [{}]; visual {}{}; {}{}",
                    plan_label(id),
                    names,
                    deliverables,
                    requirement["visual"].as_str().unwrap_or_default(),
                    requirement["visual_target"]
                        .as_str()
                        .map(|target| format!(" ({})", plan_label(target)))
                        .unwrap_or_default(),
                    requirement["coverage"].as_str().unwrap_or_default(),
                    suffix
                ));
            }
            if requirements.len() > MAX_TEXT_ITEMS {
                text.push(format!(
                    "{} more requirement(s) in structured requirements.",
                    requirements.len() - MAX_TEXT_ITEMS
                ));
            }
        }
        if configured.requirements.is_empty() {
            text.push("No operator-declared requirements: task coverage is not independently assessed. To establish a mapping, configure named verification.commands and verification.requirements.<id>.checks; optional deliverables bind working-state IDs. Do not invent checks or silently edit operator configuration.".to_owned());
        }
        let local = self.step_checks.eval_checks.snapshot(&self.workspace);
        if let Some(receipts) = local["receipts"].as_array() {
            text.push("Artifact-local Eval checks (newest first; source freshness only, no command or requirement credit):".into());
            for receipt in receipts.iter().rev().take(MAX_TEXT_ITEMS) {
                text.push(format!(
                    "  {}: {} — {} ({} @ {}; source {})",
                    receipt["runtime"].as_str().unwrap_or_default(),
                    plan_label(receipt["name"].as_str().unwrap_or_default()),
                    if receipt["passed"] == true {
                        "passed"
                    } else {
                        "failed"
                    },
                    plan_label(receipt["source"]["path"].as_str().unwrap_or_default()),
                    receipt["source"]["sha256"]
                        .as_str()
                        .and_then(|s| s.get(..12))
                        .unwrap_or_default(),
                    receipt["freshness"].as_str().unwrap_or_default()
                ));
            }
            if receipts.len() > MAX_TEXT_ITEMS || local["omitted"] != 0 {
                text.push(format!(
                    "{} retained local receipt(s); {} older omitted.",
                    receipts.len(),
                    local["omitted"]
                ));
            }
        }
        text.push("To execute, call verify with targets naming a check (or a test file); omit arguments after edits for the focused gate selection. Normal approvals still apply.".to_owned());
        ToolOutput {
            text: text.join("\n"),
            is_error: false,
            execution: Default::default(),
            data: Some(json!({
            "mode":"plan", "ran":false, "revision":revision,
            "evidence_basis":"recorded_effect_revision_not_revalidated",
            "change_impact": {
                "basis":"checkpointed_turn_paths_only",
                "paths":path_rows, "path_count":paths.len(),
                "omitted_paths":paths.len().saturating_sub(MAX_CHECKS),
                "symbol_consumers":"not_resolved",
                "uncheckpointed_effects":self.step_checks.has_uncheckpointed_operations(),
                "selection_limits":plan_limits.iter().take(MAX_CHECKS).collect::<Vec<_>>(),
                "omitted_selection_limits":plan_limits.len().saturating_sub(MAX_CHECKS),
            },
            "checks":rows,"check_count":checks.len(),
            "omitted_checks":checks.len().saturating_sub(MAX_CHECKS),
            "requirements":coverage,
            "artifact_local_checks":local,
            })),
        }
    }
}

fn plan_label(text: &str) -> String {
    crate::agent::safety::guard::clip_evidence(text, 120)
}
