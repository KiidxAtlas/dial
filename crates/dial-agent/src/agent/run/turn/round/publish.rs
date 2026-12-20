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
        let (artifact, retain_notice) = match self.workspace.artifacts() {
            Some(store) => match store.retain(&output.text) {
                Ok(uri) => (Some(uri), None),
                Err(error) => (
                    None,
                    Some(format!(
                        "\n[Complete tool evidence could not be retained: {error:#}]"
                    )),
                ),
            },
            None => (None, None),
        };
        let failed_or_incomplete = output.is_error
            || (call.name == "bash"
                && output
                    .process_outcome()
                    .is_some_and(|p| p.exit_code != Some(0) || !p.output_complete));
        let limit = crate::agent::workflow::efficiency::local_preview_limit(
            &self.config.efficiency,
            self.context_window(),
            &call.name,
            failed_or_incomplete,
            artifact.is_some(),
            self.local_profile_active() && !self.hermetic,
        );
        let limit = budget.limit(
            call,
            &output,
            limit,
            artifact.is_some(),
            duplicate.is_some(),
            pending,
        );
        let edit = crate::agent::workflow::efficiency::edit_result(
            &call.name,
            &output,
            artifact.is_some(),
        );
        let compact = (!is_duplicate)
            .then(|| {
                crate::agent::workflow::efficiency::compact_command(
                    call,
                    &output,
                    artifact.as_deref(),
                )
            })
            .flatten();
        let (mut body, dropped) = crate::agent::workflow::efficiency::visible_result(
            compact
                .as_deref()
                .or(edit.as_deref())
                .unwrap_or(&output.text),
            limit,
            duplicate,
        );
        let dropped = dropped || edit.is_some() || compact.is_some();
        let mut presentation_changed = body != output.text;
        if call.name == "bash"
            && !is_duplicate
            && status != tools::ToolStatus::Blocked
            && let Some(source) = self.command_failure_source(&output)
        {
            body.push_str("\n\n");
            body.push_str(&source);
            presentation_changed = true;
        }
        if presentation_changed {
            let integrity = output.execution.output.get_or_insert_with(Default::default);
            integrity.mark_presentation_partial();
        }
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
        if let Some(uri) = &artifact
            && !body.contains("[Complete tool evidence:")
        {
            crate::agent::workflow::efficiency::evidence_link(&mut body, uri, dropped);
        }
        if let Some(notice) = &retain_notice {
            body.push_str(notice);
        }
        if let Some(note) = &search_note {
            body.push_str(note);
        }
        if let Some(note) = repro_advice {
            body.push_str(note);
        }
        if let Some(note) = elapsed_note(&call.name, tool_seconds) {
            body.push_str(&note);
        }
        budget.spend(body.len());
        self.efficiency_metrics
            .result(call, artifact.as_deref(), &output.text, &body);
        let mut message = llm::tool_message(&call.id, &body);
        crate::tools::surface::outcome::annotate(&mut message, &output);
        crate::agent::compact::snapcompact::views::mark(&mut message, call, &output);
        message["dial_evidence"] = json!({"artifact":artifact,"is_error":output.is_error});
        if let Some(class) = crate::telemetry::error_class(&call.name, status, &output) {
            message["dial_evidence"]["error_class"] = json!(class);
        }
        message["is_error"] = json!(output.is_error);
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
                && compact.is_none()
                && matches!(call.name.as_str(), "bash" | "find" | "grep" | "read")
                && let Some(uri) = artifact.as_deref()
                && let Some(request) = state["current_instruction"].as_str()
                && let Some(group) =
                    crate::agent::workflow::evidence::shadow_preview(request, &output.text, limit)
                && !body.contains(group)
            {
                self.efficiency_metrics.shadow_candidate(uri);
            }
            let mut uris = state["truncated_artifacts"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let before = uris.len();
            for uri in artifact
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
        if call.name == "read" && !output.is_error && !is_duplicate {
            let mut observation = call.arguments.clone();
            if let Some(args) = observation.as_object_mut() {
                args.remove("i");
                args.remove("fresh");
            }
            // A normal anchored read stamps the actual snapshot, not the requested path.
            let sha = output
                .data
                .as_ref()
                .and_then(|data| data["read_coverage"]["source_sha256"].as_str());
            if let Some(sha) = sha
                && let Some((path, _)) = output
                    .text
                    .lines()
                    .next()
                    .and_then(|line| line.strip_prefix('['))
                    .and_then(|line| line.strip_suffix(']'))
                    .and_then(|line| line.rsplit_once('#'))
                && path.len() <= 96
                && !path.chars().any(char::is_control)
            {
                message["dial_evidence"]["source"] = json!({"path":path,"sha":sha});
            }
            message["dial_evidence"]["observation"] = json!(observation.to_string());
        }
        if let Some(image) = image {
            message["dial_images"] = json!([image]);
        }
        if let Some(media) = output
            .data
            .as_ref()
            .and_then(|data| data["dial_media"].as_array())
            .filter(|media| !media.is_empty())
        {
            message["dial_media"] = json!(media);
        }
        if matches!(call.name.as_str(), "ask" | "eval")
            && let Some(images) = output
                .data
                .as_ref()
                .and_then(|data| data["dial_images"].as_array())
            && !images.is_empty()
        {
            message["dial_images"] = json!(images);
        }
        crate::agent::workflow::questions::project_callbacks(
            &mut message,
            std::mem::take(&mut self.callback_question_results),
            limit,
        );
        // Every image a read reported viewing (one per `path`, or each `paths` entry that read),
        // or every file `image_gen` just wrote, is attached so a vision model can inspect it
        // (and regenerate when it misses the request), and previewed in the transcript.
        let attach: Vec<PathBuf> = match call.name.as_str() {
            "read" => llm::images::read_receipt_images(&call.arguments, &output.text)
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            crate::tools::net::image_gen::TOOL => {
                self.written_images(&output, call.arguments["output"].as_str())
            }
            _ => Vec::new(),
        };
        if !output.is_error && !self.hermetic {
            let mut attached = Vec::new();
            for path in attach.iter().filter(|path| llm::images::is_image(path)) {
                let authorized = (call.name == "read")
                    .then(|| llm::images::authorized_user_reference(&self.session.messages(), path))
                    .flatten();
                let attachment = if let Some(image) = authorized {
                    Ok(image)
                } else {
                    self.workspace
                        .resolve(path.to_string_lossy().as_ref())
                        .map_err(anyhow::Error::msg)
                        .and_then(|absolute| {
                            let relative = absolute
                                .strip_prefix(self.workspace.root())
                                .context("image resolves outside the project")?;
                            llm::images::attachment(self.workspace.root(), relative)
                        })
                };
                match attachment {
                    Ok(image) => attached.push(image),
                    Err(error) => ui.notice(&format!("Image attachment unavailable: {error:#}")),
                }
            }
            if !attached.is_empty() {
                message["dial_images"] = json!(attached);
            }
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
        if crate::agent::workflow::exploration::TOOL_NAMES.contains(&call.name.as_str())
            && !output.is_error
        {
            message["dial_exploration_result"] = json!(true);
        }
        if !self.hermetic && !self.local_profile_active() && !output.is_error {
            let model = crate::agent::window::file_handles::model_result(
                &self.workspace,
                call,
                message["content"].as_str().unwrap_or(""),
            );
            if message["content"].as_str() != Some(model.as_str()) {
                message["dial_model_content"] = json!(model);
            }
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

/// Tools whose duration depends on the requested work. Their results always state elapsed time so
/// the model can calibrate the cost of its next call; any other tool states it once it is slow.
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
/// which already carries the time.
fn elapsed_note(name: &str, seconds: f64) -> Option<String> {
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    if seconds < SLOW_TOOL_SECS && !TIMED_TOOLS.contains(&name) {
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
