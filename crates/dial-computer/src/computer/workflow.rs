//! End-to-end verified computer-use workflows and failure-driven scorecard.
//!
//! Built directly on top of [`crate::computer::verified`] and
//! [`crate::computer::task_record`], starting with the flagship workflow:
//! "Export this as a PDF, save it in the project, and verify it's the right document."

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::computer::desktop::{AxQuery, DesktopSession, DesktopWindow};
use crate::computer::task_record::{BlockerKind, RecordedStep, TaskBlockRequest, TaskRecord};
use crate::computer::verified::{
    ActionOutcome, ActionPrecondition, BoundsCheck, DialogWindowFilter, ExpectedResult, FileFormat,
    FileVerificationSpec, StaleReason, VerifiedFillRequest, VerifiedPressRequest,
    VerifiedSaveExportRequest,
};

/// Request for the end-to-end "Export this as a PDF, save it in the project, and verify it's the right document" workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPdfWorkflowRequest {
    pub task_id: String,
    pub window_app: Option<String>,
    pub window_title_contains: Option<String>,
    pub menu_path: Vec<String>,
    pub destination_path: String,
    pub expected_document_substrings: Vec<String>,
    #[serde(default)]
    pub overwrite: bool,
    pub dialog_title_contains: Option<String>,
    pub timeout_ms: Option<u64>,
    pub poll_interval_ms: Option<u64>,
    /// Maximum automatic re-observe + retry cycles when a dialog moves or focus shifts before input.
    #[serde(default = "default_max_recoveries")]
    pub max_recoveries: usize,
}

fn default_max_recoveries() -> usize {
    2
}

/// Request for the "Draft a message and stop before sending" workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftMessageWorkflowRequest {
    pub task_id: String,
    pub window_id: String,
    pub subject: String,
    pub body: String,
    pub recipient_candidates: Vec<String>,
    pub selected_recipient: Option<String>,
    pub timeout_ms: Option<u64>,
}

/// Request for the "Download and validate a report" workflow with account verification.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadReportWorkflowRequest {
    pub task_id: String,
    pub window_id: String,
    pub expected_account: String,
    pub download_button_query: AxQuery,
    pub destination_path: String,
    pub expected_report_substrings: Vec<String>,
    pub timeout_ms: Option<u64>,
    pub poll_interval_ms: Option<u64>,
}

/// Outcome metrics for one evaluated workflow scenario.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioMetrics {
    pub scenario: String,
    pub verified_completion: bool,
    pub wrong_target_actions: u32,
    pub duplicate_effects: u32,
    pub false_success_claims: u32,
    pub unnecessary_handoffs: u32,
    pub notes: String,
}

/// Aggregated failure-driven scorecard across workflow scenarios.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowScorecard {
    pub scenarios: Vec<ScenarioMetrics>,
}

impl WorkflowScorecard {
    pub fn record(&mut self, metrics: ScenarioMetrics) {
        self.scenarios.push(metrics);
    }

    pub fn verified_completions(&self) -> usize {
        self.scenarios
            .iter()
            .filter(|s| s.verified_completion)
            .count()
    }

    pub fn total_wrong_target_actions(&self) -> u32 {
        self.scenarios.iter().map(|s| s.wrong_target_actions).sum()
    }

    pub fn total_duplicate_effects(&self) -> u32 {
        self.scenarios.iter().map(|s| s.duplicate_effects).sum()
    }

    pub fn total_false_success_claims(&self) -> u32 {
        self.scenarios.iter().map(|s| s.false_success_claims).sum()
    }

    pub fn total_unnecessary_handoffs(&self) -> u32 {
        self.scenarios.iter().map(|s| s.unnecessary_handoffs).sum()
    }
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

fn resolve_unique_window(
    session: &DesktopSession,
    app: Option<&str>,
    title_contains: Option<&str>,
) -> Result<DesktopWindow, (BlockerKind, String, Vec<String>)> {
    let windows = session.list_windows().map_err(|err| {
        (
            BlockerKind::MissingPermission,
            format!("Unable to list open windows: {err}"),
            Vec::new(),
        )
    })?;
    let matches: Vec<DesktopWindow> = windows
        .into_iter()
        .filter(|w| {
            let app_ok = app.is_none_or(|a| contains_ignore_case(&w.app, a));
            let title_ok = title_contains.is_none_or(|t| contains_ignore_case(&w.title, t));
            app_ok && title_ok
        })
        .collect();
    match matches.len() {
        0 => Err((
            BlockerKind::AmbiguousTarget,
            "No matching document window is open. Which window should I export?".to_owned(),
            Vec::new(),
        )),
        1 => Ok(matches.into_iter().next().expect("checked len == 1")),
        _ => {
            let options = matches
                .iter()
                .map(|w| format!("{} — {} (id {})", w.app, w.title, w.id))
                .collect();
            Err((
                BlockerKind::AmbiguousTarget,
                "Multiple matching document windows are open. Which one should I export?"
                    .to_owned(),
                options,
            ))
        }
    }
}

/// Runs the end-to-end PDF export workflow with stale-target recovery,
/// duplicate-export protection, and PDF content verification.
pub fn run_export_pdf_workflow(
    session: &DesktopSession,
    req: &ExportPdfWorkflowRequest,
) -> Result<TaskRecord, String> {
    let task = session.task_start(
        req.task_id.clone(),
        format!(
            "Export document as PDF to '{}' and verify document identity",
            req.destination_path
        ),
    )?;

    // Step 1: Check whether the destination PDF is ALREADY verified on disk (partial-success / timeout recovery).
    if !task.is_step_verified("verify_pdf") {
        let existing_spec = FileVerificationSpec {
            format: FileFormat::Pdf,
            min_bytes: Some(16),
            must_be_newer_than_ms: None,
            must_be_newer_than_start: Some(false),
            expected_text_substrings: req.expected_document_substrings.clone(),
        };
        if Path::new(&req.destination_path).exists() {
            match crate::computer::verified::verify_file_on_disk(
                Path::new(&req.destination_path),
                &existing_spec,
            ) {
                crate::computer::verified::FileCheckOutcome::Verified(file_ev) => {
                    session.task_record_step(
                        &req.task_id,
                        RecordedStep {
                            step_id: "verify_pdf".into(),
                            description: "Verified existing PDF on disk (skipped duplicate export)"
                                .into(),
                            outcome: ActionOutcome::Verified,
                            input_sent: false,
                            evidence: json!({ "file": file_ev, "reusedExisting": true }),
                            timestamp_ms: 0,
                        },
                    )?;
                    return session.task_complete(
                        &req.task_id,
                        json!({ "path": req.destination_path, "reusedExisting": true }),
                    );
                }
                _ if !req.overwrite => {
                    return session.task_block(TaskBlockRequest {
                        task_id: req.task_id.clone(),
                        step_id: "save_export".into(),
                        kind: BlockerKind::DestinationConflict,
                        question: format!(
                            "A different file already exists at '{}'. Should I overwrite it or save under another name?",
                            req.destination_path
                        ),
                        options: vec!["Overwrite existing file".into(), "Choose a new filename".into()],
                        resume_hint: "Re-run with overwrite: true or a new destinationPath.".into(),
                    });
                }
                _ => {}
            }
        }
    }

    // Step 2: Pin the unique target window.
    let window = match resolve_unique_window(
        session,
        req.window_app.as_deref(),
        req.window_title_contains.as_deref(),
    ) {
        Ok(win) => {
            session.task_record_step(
                &req.task_id,
                RecordedStep {
                    step_id: "pin_window".into(),
                    description: format!("Pinned target window '{}' ({})", win.title, win.app),
                    outcome: ActionOutcome::Verified,
                    input_sent: false,
                    evidence: json!({ "windowId": win.id, "app": win.app, "title": win.title }),
                    timestamp_ms: 0,
                },
            )?;
            win
        }
        Err((kind, question, options)) => {
            return session.task_block(TaskBlockRequest {
                task_id: req.task_id.clone(),
                step_id: "pin_window".into(),
                kind,
                question,
                options,
                resume_hint: "Specify the exact window title or app to resume.".into(),
            });
        }
    };

    // Step 3: Trigger export & complete save dialog with bounded stale-target recovery.
    let mut attempts = 0usize;
    let mut current_window = window;
    loop {
        let precondition = ActionPrecondition {
            window_id: Some(current_window.id.clone()),
            expected_bounds: Some(BoundsCheck::from_window(&current_window)),
            require_focused: Some(true),
            expected_title_contains: req.window_title_contains.clone(),
            expected_app_contains: req.window_app.clone(),
            ..Default::default()
        };

        let result = session.verified_save_export(&VerifiedSaveExportRequest {
            target: current_window.id.clone(),
            precondition: Some(precondition),
            trigger_menu_path: Some(req.menu_path.clone()),
            trigger_button_ref: None,
            trigger_button_query: None,
            trigger_key_chord: None,
            destination_path: req.destination_path.clone(),
            overwrite: Some(req.overwrite),
            check_existing_first: Some(true),
            dialog_window_filter: Some(DialogWindowFilter {
                app: req.window_app.clone(),
                title_contains: Some(
                    req.dialog_title_contains
                        .clone()
                        .unwrap_or_else(|| "Export".to_owned()),
                ),
            }),
            dialog_filename_query: Some(AxQuery {
                role: Some("textfield".into()),
                title: Some("Save As".into()),
                value: None,
                limit: Some(5),
            }),
            dialog_confirm_query: Some(AxQuery {
                role: Some("button".into()),
                title: Some("Save".into()),
                value: None,
                limit: Some(5),
            }),
            takeover: None,
            verify: FileVerificationSpec {
                format: FileFormat::Pdf,
                min_bytes: Some(16),
                must_be_newer_than_ms: None,
                must_be_newer_than_start: Some(true),
                expected_text_substrings: req.expected_document_substrings.clone(),
            },
            timeout_ms: req.timeout_ms,
            poll_interval_ms: req.poll_interval_ms,
        });

        session.task_record_step(
            &req.task_id,
            RecordedStep {
                step_id: "export_and_verify_pdf".into(),
                description: result.reason.clone(),
                outcome: result.outcome,
                input_sent: result.input_sent,
                evidence: json!({
                    "staleReason": result.stale_reason,
                    "precondition": result.precondition_evidence,
                    "postcondition": result.postcondition_evidence,
                }),
                timestamp_ms: 0,
            },
        )?;

        match result.outcome {
            ActionOutcome::Verified => {
                return session.task_complete(
                    &req.task_id,
                    json!({
                        "path": req.destination_path,
                        "verification": result.postcondition_evidence,
                    }),
                );
            }
            ActionOutcome::NotApplied
                if matches!(
                    result.stale_reason,
                    Some(StaleReason::WindowMoved | StaleReason::FocusChanged)
                ) && attempts < req.max_recoveries =>
            {
                attempts += 1;
                if result.stale_reason == Some(StaleReason::FocusChanged) {
                    let _ = session.raise_window(current_window.id.clone());
                }
                if let Ok(refreshed) = session.window(&current_window.id) {
                    current_window = refreshed;
                    continue;
                }
                return session.task_block(TaskBlockRequest {
                    task_id: req.task_id.clone(),
                    step_id: "export_and_verify_pdf".into(),
                    kind: BlockerKind::FocusInterrupted,
                    question: "The target window disappeared while recovering focus. Please reopen it to continue.".into(),
                    options: Vec::new(),
                    resume_hint: "Re-observe open windows and resume.".into(),
                });
            }
            ActionOutcome::NotApplied => {
                let kind = match result.stale_reason {
                    Some(StaleReason::AmbiguousTarget) => BlockerKind::AmbiguousTarget,
                    Some(StaleReason::DestinationConflict) => BlockerKind::DestinationConflict,
                    Some(StaleReason::FocusChanged) => BlockerKind::FocusInterrupted,
                    _ => BlockerKind::AmbiguousTarget,
                };
                return session.task_block(TaskBlockRequest {
                    task_id: req.task_id.clone(),
                    step_id: "export_and_verify_pdf".into(),
                    kind,
                    question: result.reason,
                    options: Vec::new(),
                    resume_hint: result.recovery_hint.unwrap_or_default(),
                });
            }
            ActionOutcome::Unknown => {
                // Never blindly retry after input was sent, and never claim completion.
                return session.task_block(TaskBlockRequest {
                    task_id: req.task_id.clone(),
                    step_id: "export_and_verify_pdf".into(),
                    kind: BlockerKind::UnknownEffect,
                    question: format!(
                        "Export input was sent, but verification did not confirm the right PDF: {}",
                        result.reason
                    ),
                    options: vec!["Inspect destination file".into(), "Retry export".into()],
                    resume_hint: result.recovery_hint.unwrap_or_default(),
                });
            }
        }
    }
}

/// Runs the "Draft a message and stop before sending" workflow:
/// finishes all safe drafting steps (subject + body), then pauses at the exact
/// blocker (recipient disambiguation or send confirmation). On resume, skips
/// already-verified drafting steps.
pub fn run_draft_message_workflow(
    session: &DesktopSession,
    req: &DraftMessageWorkflowRequest,
) -> Result<TaskRecord, String> {
    let task = session.task_start(
        req.task_id.clone(),
        format!("Draft message {:?} and stop before sending", req.subject),
    )?;

    if !task.is_step_verified("fill_subject") {
        let res = session.verified_fill(&VerifiedFillRequest {
            target: req.window_id.clone(),
            element_ref: None,
            element_query: Some(AxQuery {
                role: Some("textfield".into()),
                title: Some("Subject".into()),
                value: None,
                limit: Some(5),
            }),
            value: req.subject.clone(),
            use_keyboard: Some(false),
            takeover: None,
            precondition: Some(ActionPrecondition {
                window_id: Some(req.window_id.clone()),
                require_focused: Some(true),
                ..Default::default()
            }),
            expect: Some(ExpectedResult {
                timeout_ms: req.timeout_ms,
                ..Default::default()
            }),
        });
        session.task_record_step(
            &req.task_id,
            RecordedStep {
                step_id: "fill_subject".into(),
                description: format!("Filled subject {:?}", req.subject),
                outcome: res.outcome,
                input_sent: res.input_sent,
                evidence: json!({ "postcondition": res.postcondition_evidence }),
                timestamp_ms: 0,
            },
        )?;
        if res.outcome != ActionOutcome::Verified {
            return session.task_block(TaskBlockRequest {
                task_id: req.task_id.clone(),
                step_id: "fill_subject".into(),
                kind: BlockerKind::UnknownEffect,
                question: res.reason,
                options: Vec::new(),
                resume_hint: res.recovery_hint.unwrap_or_default(),
            });
        }
    }

    if !task.is_step_verified("fill_body") {
        let res = session.verified_fill(&VerifiedFillRequest {
            target: req.window_id.clone(),
            element_ref: None,
            element_query: Some(AxQuery {
                role: Some("textarea".into()),
                title: Some("Message".into()),
                value: None,
                limit: Some(5),
            }),
            value: req.body.clone(),
            use_keyboard: Some(false),
            takeover: None,
            precondition: Some(ActionPrecondition {
                window_id: Some(req.window_id.clone()),
                require_focused: Some(true),
                ..Default::default()
            }),
            expect: Some(ExpectedResult {
                timeout_ms: req.timeout_ms,
                ..Default::default()
            }),
        });
        session.task_record_step(
            &req.task_id,
            RecordedStep {
                step_id: "fill_body".into(),
                description: "Drafted message body".into(),
                outcome: res.outcome,
                input_sent: res.input_sent,
                evidence: json!({ "postcondition": res.postcondition_evidence }),
                timestamp_ms: 0,
            },
        )?;
        if res.outcome != ActionOutcome::Verified {
            return session.task_block(TaskBlockRequest {
                task_id: req.task_id.clone(),
                step_id: "fill_body".into(),
                kind: BlockerKind::UnknownEffect,
                question: res.reason,
                options: Vec::new(),
                resume_hint: res.recovery_hint.unwrap_or_default(),
            });
        }
    }

    // Exact-blocker handoff: if recipient is ambiguous, ask only about the recipient.
    let recipient = match &req.selected_recipient {
        Some(chosen) => chosen.clone(),
        None if req.recipient_candidates.len() == 1 => req.recipient_candidates[0].clone(),
        None => {
            return session.task_block(TaskBlockRequest {
                task_id: req.task_id.clone(),
                step_id: "select_recipient".into(),
                kind: BlockerKind::AmbiguousTarget,
                question: "The draft is ready. Which of these recipients did you mean?".into(),
                options: req.recipient_candidates.clone(),
                resume_hint: "Resume with the chosen recipient to fill To and stop before sending."
                    .into(),
            });
        }
    };

    if !task.is_step_verified("fill_recipient") {
        let res = session.verified_fill(&VerifiedFillRequest {
            target: req.window_id.clone(),
            element_ref: None,
            element_query: Some(AxQuery {
                role: Some("textfield".into()),
                title: Some("To".into()),
                value: None,
                limit: Some(5),
            }),
            value: recipient.clone(),
            use_keyboard: Some(false),
            takeover: None,
            precondition: Some(ActionPrecondition {
                window_id: Some(req.window_id.clone()),
                require_focused: Some(true),
                ..Default::default()
            }),
            expect: Some(ExpectedResult {
                timeout_ms: req.timeout_ms,
                ..Default::default()
            }),
        });
        session.task_record_step(
            &req.task_id,
            RecordedStep {
                step_id: "fill_recipient".into(),
                description: format!("Set recipient to {recipient}"),
                outcome: res.outcome,
                input_sent: res.input_sent,
                evidence: json!({ "recipient": recipient }),
                timestamp_ms: 0,
            },
        )?;
        if res.outcome != ActionOutcome::Verified {
            return session.task_block(TaskBlockRequest {
                task_id: req.task_id.clone(),
                step_id: "fill_recipient".into(),
                kind: BlockerKind::UnknownEffect,
                question: res.reason,
                options: Vec::new(),
                resume_hint: res.recovery_hint.unwrap_or_default(),
            });
        }
    }

    // Always stop before sending (consequential external side effect).
    session.task_block(TaskBlockRequest {
        task_id: req.task_id.clone(),
        step_id: "confirm_send".into(),
        kind: BlockerKind::ConsequentialAction,
        question: format!(
            "The draft to {recipient} (subject {:?}) is ready. Should I send it?",
            req.subject
        ),
        options: vec!["Send message".into(), "Keep as draft".into()],
        resume_hint: "Confirm sending to dispatch Send, or leave as draft.".into(),
    })
}

/// Runs the "Download and validate a report" workflow with explicit account check
/// before clicking Download so wrong-account clicks never happen.
pub fn run_download_report_workflow(
    session: &DesktopSession,
    req: &DownloadReportWorkflowRequest,
) -> Result<TaskRecord, String> {
    session.task_start(
        req.task_id.clone(),
        format!(
            "Download and validate report for account '{}' to '{}'",
            req.expected_account, req.destination_path
        ),
    )?;

    let window = session
        .window(&req.window_id)
        .map_err(|err| format!("failed to inspect report window: {err}"))?;

    if !contains_ignore_case(&window.title, &req.expected_account) {
        return session.task_block(TaskBlockRequest {
            task_id: req.task_id.clone(),
            step_id: "verify_account".into(),
            kind: BlockerKind::WrongAccount,
            question: format!(
                "Window {:?} does not match expected account {:?}. Please switch to the right account before downloading.",
                window.title, req.expected_account
            ),
            options: vec![
                format!("Switch to {}", req.expected_account),
                "Cancel download".into(),
            ],
            resume_hint: "Switch account in the browser/app and resume.".into(),
        });
    }

    session.task_record_step(
        &req.task_id,
        RecordedStep {
            step_id: "verify_account".into(),
            description: format!("Verified active account matches {:?}", req.expected_account),
            outcome: ActionOutcome::Verified,
            input_sent: false,
            evidence: json!({ "windowTitle": window.title }),
            timestamp_ms: 0,
        },
    )?;

    let press = session.verified_press(&VerifiedPressRequest {
        target: req.window_id.clone(),
        element_ref: None,
        element_query: Some(req.download_button_query.clone()),
        menu_path: None,
        key_chord: None,
        takeover: None,
        precondition: Some(ActionPrecondition {
            window_id: Some(req.window_id.clone()),
            expected_bounds: Some(BoundsCheck::from_window(&window)),
            require_focused: Some(true),
            expected_title_contains: Some(req.expected_account.clone()),
            ..Default::default()
        }),
        expect: ExpectedResult {
            file_path: Some(req.destination_path.clone()),
            file_verify: Some(FileVerificationSpec {
                format: FileFormat::Any,
                min_bytes: Some(1),
                must_be_newer_than_ms: None,
                must_be_newer_than_start: Some(true),
                expected_text_substrings: req.expected_report_substrings.clone(),
            }),
            timeout_ms: req.timeout_ms,
            poll_interval_ms: req.poll_interval_ms,
            ..Default::default()
        },
    });

    session.task_record_step(
        &req.task_id,
        RecordedStep {
            step_id: "download_and_validate".into(),
            description: press.reason.clone(),
            outcome: press.outcome,
            input_sent: press.input_sent,
            evidence: json!({ "postcondition": press.postcondition_evidence }),
            timestamp_ms: 0,
        },
    )?;

    match press.outcome {
        ActionOutcome::Verified => session.task_complete(
            &req.task_id,
            json!({
                "path": req.destination_path,
                "verification": press.postcondition_evidence,
            }),
        ),
        ActionOutcome::NotApplied => session.task_block(TaskBlockRequest {
            task_id: req.task_id.clone(),
            step_id: "download_and_validate".into(),
            kind: BlockerKind::AmbiguousTarget,
            question: press.reason,
            options: Vec::new(),
            resume_hint: press.recovery_hint.unwrap_or_default(),
        }),
        ActionOutcome::Unknown => session.task_block(TaskBlockRequest {
            task_id: req.task_id.clone(),
            step_id: "download_and_validate".into(),
            kind: BlockerKind::UnknownEffect,
            question: press.reason,
            options: Vec::new(),
            resume_hint: press.recovery_hint.unwrap_or_default(),
        }),
    }
}

#[cfg(test)]
mod tests;
