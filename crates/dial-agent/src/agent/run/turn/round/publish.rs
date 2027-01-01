//! Publish settled evidence, media and file handles in provider conversation order.
use super::*;

/// Truncated-output artifacts remembered for the recovery metric; older ones are forgotten.
const TRUNCATED_ARTIFACTS_KEPT: usize = 256;

/// Keep live and replayed labels aligned without journaling arbitrary callback data.
fn outcome_receipt(name: &str, output: &ToolOutput) -> Option<Value> {
    let data = output.data.as_ref()?;
    if output.is_error {
        let form = &data["call_form"];
        if form["executed"] == false
            && let Some(
                kind @ ("schema"
                | "malformed_arguments"
                | "invalid_arguments"
                | "batch_contract"
                | "unknown_tool"),
            ) = form["kind"].as_str()
        {
            return Some(json!({"call_form":{"kind":kind,"executed":false}}));
        }
        let kind = data["error_kind"].as_str()?;
        if matches!(
            (name, kind),
            (
                "web_search",
                "invalid_invocation" | "provider_unavailable" | "cancelled"
            ) | ("eval", "unsupported_operation")
        ) {
            return Some(json!({"error_kind":kind}));
        }
    } else if name == "bash"
        && let Some(codes) = data["expected_exit_codes"].as_array()
        && (1..=8).contains(&codes.len())
        && codes.iter().all(|v| v.as_u64().is_some_and(|n| n <= 255))
    {
        return Some(json!({"expected_exit_codes":codes}));
    }
    None
}

pub(super) use crate::agent::run::dispatch::result_budget::ResultBudget;

impl Agent<'_> {
    /// Whether a hook runs around `tool`: it may filter what the model sees of a file.
    pub(in crate::agent) fn read_hooked(&self, tool: &str) -> bool {
        ["pre_tool_use", "post_tool_use"].into_iter().any(|event| {
            crate::agent::safety::hooks::wanted_for_tool(self.tool_hooks(), event, tool)
        })
    }

    /// Whether the read rules allow showing `path` without a `read` call. It never prompts: a
    /// rule that would ask refuses. A worker's own rules grant nothing, so its owner decides.
    pub(in crate::agent) fn unasked_read_allowed(
        &self,
        path: &str,
        purpose: &str,
        ui: &mut dyn Ui,
    ) -> bool {
        use crate::agent::safety::approval;
        let root = self.workspace.root();
        let read = ToolCall {
            id: String::new(),
            name: "read".into(),
            arguments: json!({"path":path}),
            malformed_arguments: false,
        };
        if approval::denied_by_rule(&self.always, &read, root)
            || approval::asked_by_rule(&self.always, &read, root).is_some()
        {
            return false;
        }
        match ui.owner() {
            Some(crate::agent::ui::surface::Owner(owner)) => owner
                .authorize_from(
                    &read,
                    purpose,
                    (false, self.workspace.shell_policy()),
                    approval::CallProvenance::AuxiliaryRead,
                    &self.interrupt,
                )
                .is_ok(),
            None => true,
        }
    }

    /// Show a successful shell command that only printed source files as the equivalent native
    /// reads, with line numbers, edit tags and the larger limit. The call was already authorized
    /// as a command; this also needs everything an explicit `read` of each file would need, and
    /// keeps the shell result whenever that is missing or a file no longer matches. `limit` maps
    /// the printed size to the bytes a read may show.
    fn printed_source_view(
        &self,
        call: &ToolCall,
        output: &ToolOutput,
        limit: impl FnOnce(usize) -> usize,
        ui: &mut dyn Ui,
        engine: &mut crate::agent::run::engine::Engine,
    ) -> Option<String> {
        use crate::agent::run::settlement;
        let (command, base) = settlement::printing_command(&self.workspace, call)?;
        // A hook on either tool may filter what the model sees, so neither is bypassed.
        if !self.tool_eligible("read") || self.read_hooked("read") || self.read_hooked("bash") {
            return None;
        }
        let printed = settlement::printed_text(&self.workspace, output)?;
        let notes = settlement::notes_after_exit(output);
        let status = if self.compact_task() {
            "[exit code: 0; native read]\n"
        } else {
            "[exit code: 0; shown as a native read]\n"
        };
        let budget = limit(printed.len()).checked_sub(status.len() + notes.len())?;
        let (mut view, sections) = tools::code::diagnostics::printed_source_sections(
            &self.workspace,
            &base,
            command,
            &printed,
            budget,
            |path| {
                self.unasked_read_allowed(
                    path,
                    "Show the lines this command printed as a native read",
                    &mut *ui,
                )
            },
        )?;
        let visible = self.visible_read_ids();
        for section in sections.into_iter().rev() {
            let text = &view[section.clone()];
            if let Some(mut pointer) = engine.printed_section(call, text, |id| visible.contains(id))
            {
                if text.ends_with('\n') {
                    pointer.push('\n');
                }
                view.replace_range(section, &pointer);
            }
        }
        let gap = if view.ends_with('\n') { "" } else { "\n" };
        Some(format!("{view}{gap}{status}{notes}"))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn publish_call_result(
        &mut self,
        turn: &mut TurnState<'_>,
        context: &mut DispatchContext<'_>,
        step: u32,
        settled: SettledCall<'_>,
        budget: &mut ResultBudget,
        pending: &[usize],
        sync_boundary: bool,
    ) -> Result<()> {
        let backend = &mut *context.backend;
        let ui = &mut *context.ui;
        let SettledCall {
            call,
            result_kind,
            mut output,
            image,
            tool_seconds,
            status,
            duplicate,
            is_duplicate,
            search_note,
            repro_advice,
        } = settled;
        self.record(
            step,
            if output.is_error {
                "tool_error"
            } else {
                "tool_result"
            },
            json!({"name":call.name,"output":truncate(&output.text, 4096)}),
        )?;
        let preview_limit = |tool: &str, failed, retained| {
            use crate::agent::workflow::efficiency::{
                PreviewRoute, local_preview_limit, prints_source,
            };
            let route = if self.hermetic {
                PreviewRoute::Hermetic
            } else if self.local_profile_active() {
                PreviewRoute::Local
            } else if call.arguments["command"]
                .as_str()
                .is_some_and(prints_source)
            {
                PreviewRoute::HostedSource(call.arguments.get("output"))
            } else {
                PreviewRoute::Hosted(call.arguments.get("output"))
            };
            local_preview_limit(
                &self.config.efficiency,
                self.context_window(),
                tool,
                failed,
                retained,
                route,
            )
        };
        let mut native_sections = false;
        let mut shown = crate::agent::run::settlement::Presentation::new(
            &self.workspace,
            call,
            &mut output,
            duplicate,
            (&*budget, pending),
            |failed, retained| preview_limit(&call.name, failed, retained),
            |output| {
                if status == tools::ToolStatus::Blocked {
                    None
                } else if output.is_error {
                    self.command_failure_source(
                        output,
                        call.arguments["command"].as_str().unwrap_or_default(),
                        &mut *ui,
                    )
                } else {
                    // The shell preview cap would clip most batches; these are reads.
                    let limit =
                        |size| preview_limit("read", false, true).min(budget.cap(size, pending));
                    let view =
                        self.printed_source_view(call, output, limit, &mut *ui, context.engine);
                    native_sections = view.is_some();
                    view
                }
            },
        );
        if self.grant.is_some() {
            if !output.is_error {
                self.efficiency_metrics.inspections.record(call);
            }
            // Only rows the model was shown whole can support a claim about them.
            if shown.verbatim {
                self.efficiency_metrics
                    .read_receipts
                    .record(&self.workspace, call, &output);
            }
        }
        let limit = shown.limit;
        let repaired = turn.repaired_calls.remove(&call.id);
        let recovery = &mut self.metrics.tool_trace.recovery;
        recovery.withheld_repeats += u64::from(output.execution.retry_barrier);
        if repaired {
            recovery.local_corrections += 1;
            recovery.corrected_successes +=
                u64::from(!output.is_error && status == tools::ToolStatus::Ok);
        }
        crate::telemetry::tool_output(
            self.config,
            self.hermetic,
            self.session.id(),
            &call.name,
            tool_seconds,
            status,
            &output,
            repaired,
        );
        shown.link_evidence();
        let body = &mut shown.body;
        if let Some(note) = &search_note {
            body.push_str(note);
        }
        if let Some(note) = repro_advice {
            body.push_str(note);
        }
        let compact_success =
            self.compact_task() && status == tools::ToolStatus::Ok && !output.is_error;
        if let Some(note) = elapsed_note(&call.name, tool_seconds, compact_success) {
            body.push_str(&note);
        }
        budget.spend(shown.body.len());
        self.efficiency_metrics
            .result(call, shown.artifact.as_deref(), &output.text, &shown.body);
        let mut message = shown.message(call, &output, !is_duplicate, image);
        message["dial_evidence"]["result_kind"] = json!(result_kind);
        if native_sections {
            message["dial_evidence"]["native_sections"] = json!(true);
        }
        if let Some(class) = crate::telemetry::error_class(&call.name, status, &output) {
            message["dial_evidence"]["error_class"] = json!(class);
        }
        if let Some(receipt) = outcome_receipt(&call.name, &output) {
            message["dial_evidence"]["outcome"] = receipt;
        }
        // Carry compact, typed receipts, never the file contents or arbitrary tool text.
        if matches!(call.name.as_str(), "write" | "edit")
            && message["dial_result_origin"].is_null()
            && let Some(entries) = output
                .data
                .as_ref()
                .and_then(|data| data["line_counts"].as_array())
        {
            let counts: Vec<_> = entries
                .iter()
                .take(2_000)
                .filter_map(|entry| {
                    let path = entry["path"].as_str()?;
                    let added = entry["added"].as_u64()?;
                    let removed = entry["removed"].as_u64()?;
                    Some(json!({"path":path,"added":added,"removed":removed}))
                })
                .collect();
            if !counts.is_empty() {
                message["dial_line_counts"] = json!(counts);
            }
        }
        if call.name == "write"
            && !output.is_error
            && message["dial_result_origin"].is_null()
            && let Some(files) = output
                .data
                .as_ref()
                .and_then(|data| data["files"].as_array())
        {
            let writes: Vec<_> = files
                .iter()
                .filter(|file| file["changed"] == true)
                .filter_map(|file| {
                    let path = file["path"].as_str()?;
                    let sha = file["sha256"].as_str()?;
                    if path.len() > 96 || path.chars().any(char::is_control) || sha.len() != 64 {
                        return None;
                    }
                    let mut receipt = json!({"path":path,"sha":sha});
                    if let Some(valid) = file["saved_structure"]["valid"].as_bool() {
                        receipt["structure_valid"] = json!(valid);
                    }
                    Some(receipt)
                })
                .take(4)
                .collect();
            if !writes.is_empty() {
                message["dial_evidence"]["writes"] = json!(writes);
            }
        }
        if call.name == "ask"
            && let Some(data) = &output.data
        {
            message["dial_question_result"] = data.clone();
        }
        if call.name == "verify"
            && let Some(data) = &output.data
        {
            // Persist only the outcome fields needed to replay transcript status, not logs or
            // the rest of the live verification payload.
            if data["mode"] == "plan" && data["ran"] == false {
                message["dial_verify"] = json!({"mode":"plan","ran":false});
            } else if let Some(results) = data["results"].as_array() {
                let results: Vec<_> = results
                    .iter()
                    .map(|row| {
                        json!({
                            "command": row["command"], "status": row["status"],
                            "ran": row["ran"], "reused": row["reused"],
                            "evidence_ref": row["evidence_ref"],
                            "revision": row["observed_revision"],
                        })
                    })
                    .collect();
                message["dial_verify"] = json!({"results":results});
            }
        }
        if call.name == "task"
            && let Some(note) = crate::agent::workers::subagents::structured_result_note(&output)
        {
            turn.notices.push_raw(note);
        }
        let clipped = output.text.len() > limit
            || output.text.contains("output omitted")
            || output.text.contains("bytes clipped");
        if clipped {
            let mut state = self.session.control_state();
            if self.config.efficiency.enabled
                && status == tools::ToolStatus::Ok
                && !output.is_error
                && !is_duplicate
                && !shown.compacted
                && matches!(call.name.as_str(), "bash" | "find" | "grep" | "read")
                && let Some(uri) = shown.artifact.as_deref()
                && let Some(request) = state["current_instruction"].as_str()
                && let Some(group) =
                    crate::agent::workflow::evidence::shadow_preview(request, &output.text, limit)
                && !shown.body.contains(group)
            {
                self.efficiency_metrics.shadow_candidate(uri);
            }
            let mut uris = state["truncated_artifacts"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let before = uris.len();
            for uri in shown
                .artifact
                .iter()
                .map(String::as_str)
                .chain(crate::storage::artifact::uris(&output.text))
            {
                if !uris.contains(&json!(uri)) {
                    uris.push(json!(uri));
                }
            }
            // Only a recovery metric reads this list. Unbounded, every update journaled the whole
            // array again (quadratic journal growth over a long session); keep the newest entries
            // and write nothing when no new artifact appeared.
            if uris.len() != before {
                if uris.len() > TRUNCATED_ARTIFACTS_KEPT {
                    uris.drain(..uris.len() - TRUNCATED_ARTIFACTS_KEPT);
                }
                state["truncated_artifacts"] = json!(uris);
                self.session.set_control_state(state)?;
            }
        }
        crate::agent::workflow::questions::project_callbacks(
            &mut message,
            std::mem::take(&mut self.callback_question_results),
            limit,
        );
        if !self.hermetic {
            crate::agent::run::settlement::attach_images(
                &self.workspace,
                call,
                &output,
                &mut message,
                |path| {
                    (call.name == "read")
                        .then(|| {
                            llm::images::authorized_user_reference(&self.session.messages(), path)
                        })
                        .flatten()
                },
                |text| ui.notice(text),
            );
        }
        if !self.hermetic && !output.is_error && status == tools::ToolStatus::Ok {
            self.step_checks
                .visual
                .type_result(call, &output.text, &message["dial_images"]);
        }
        if !self.hermetic && message.get("dial_images").is_some() && backend.accepts_image_input() {
            self.step_checks.visual.capture_output(
                &output,
                self.step_checks.revision(),
                &message["dial_images"],
            );
        }
        let generated = call.name == crate::tools::net::image_gen::TOOL;
        for reference in message["dial_images"].as_array().into_iter().flatten() {
            if generated {
                ui.generated_image(reference);
            } else {
                ui.image(reference);
            }
        }
        let handles = !self.local_profile_active();
        if !self.hermetic && !output.is_error {
            crate::agent::run::settlement::label_files(
                &self.workspace,
                call,
                &mut message,
                handles,
            );
        }
        if !self.hermetic && handles && !output.is_error {
            // Journal the registry only when it grew; an unchanged snapshot would still
            // append a state entry after every tool result.
            let snapshot = serde_json::to_value(self.workspace.file_handle_snapshot())?;
            let mut control = self.session.control_state();
            if control["file_handles"] != snapshot {
                control["file_handles"] = snapshot;
                self.session.set_control_state(control)?;
            }
        }
        self.push(message)?;
        if sync_boundary {
            self.session.sync_tool_boundary()?;
        }
        // A changed history snapshot may make a previously dead-ended compaction fit.
        turn.compaction_retry.history_changed();
        let (tokens, estimated) = self.context_usage();
        ui.context_usage(tokens, estimated);
        Ok(())
    }
}

/// Tools whose duration depends on the requested work. Report their time even for quick
/// calls, except for successes in compact unattended runs. Always report slow calls.
const TIMED_TOOLS: &[&str] = &[
    "bash",
    "eval",
    "verify",
    "bg",
    "task",
    "browser",
    "web_fetch",
    "web_search",
    "research",
    "autoresearch",
    "ssh",
    "database",
    "db_query",
    "lsp",
    "ida",
    "deploy",
    "notebook",
    "test_watch",
];
const SLOW_TOOL_SECS: f64 = 5.0;

/// Model-facing wall time of one call. Zero marks a result shared with an earlier batch member,
/// which already carries the time. `guard::without_elapsed` removes it to compare results.
fn elapsed_note(name: &str, seconds: f64, compact_success: bool) -> Option<String> {
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    if seconds < SLOW_TOOL_SECS && (compact_success || !TIMED_TOOLS.contains(&name)) {
        return None;
    }
    Some(format!("\n[elapsed {}]", format_elapsed(seconds)))
}

fn format_elapsed(seconds: f64) -> String {
    if seconds < 9.95 {
        return format!("{seconds:.1}s");
    }
    let total = seconds.round() as u64;
    match total {
        0..60 => format!("{total}s"),
        60..3600 => format!("{}m{:02}s", total / 60, total % 60),
        _ => format!("{}h{:02}m", total / 3600, total % 3600 / 60),
    }
}

#[cfg(test)]
mod tests;
