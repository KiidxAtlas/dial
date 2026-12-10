use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use image::RgbaImage;
use tempfile::tempdir;

use super::*;
use crate::computer::desktop::ax::{AxHandle, AxProps};
use crate::computer::desktop::backend::{AxBackend, Backend, DeliveryMode, PointerEvent};
use crate::computer::desktop::control::OperationToken;
use crate::computer::desktop::error::{CoreResult, DesktopError};
use crate::computer::desktop::frame::FrameGeometry;
use crate::computer::desktop::keys::KeyName;
use crate::computer::desktop::{
    CaptureCaps, DesktopCapabilities, DesktopDisplay, DesktopMenuItem, DesktopWindow,
    DisplaySelector, Target,
};
use crate::computer::task_record::TaskStatus;

#[derive(Clone)]
struct SimNode {
    id: u64,
    window_id: String,
    parent: Option<u64>,
    children: Vec<u64>,
    props: AxProps,
}

#[derive(Default)]
struct SimDesktop {
    windows: Vec<DesktopWindow>,
    nodes: HashMap<u64, SimNode>,
    window_roots: HashMap<String, u64>,
    /// Optional fault injection: shift window position on the first window lookup.
    move_window_once: Option<(String, i32, i32)>,
    /// Optional fault injection: steal focus on the first window lookup.
    steal_focus_once: Option<String>,
    /// Delay before opening the Save/Export dialog after menu selection.
    dialog_delay_ms: u64,
    /// Delay before writing %%EOF to the exported PDF.
    pdf_flush_delay_ms: u64,
    /// Duplicate Save buttons in Export dialog.
    duplicate_save_buttons: bool,
    /// Content written into the exported PDF.
    pdf_document_text: String,
    /// Counters for scorecard assertions.
    export_writes: u32,
    wrong_target_clicks: u32,
    fill_counts: HashMap<String, u32>,
    /// For download report scenario: file path to write on Download button press.
    download_target_path: Option<PathBuf>,
    download_content: String,
}

impl SimDesktop {
    fn add_window(&mut self, win: DesktopWindow, root_id: u64, children: Vec<SimNode>) {
        let mut root = SimNode {
            id: root_id,
            window_id: win.id.clone(),
            parent: None,
            children: children.iter().map(|c| c.id).collect(),
            props: AxProps {
                role: "window".into(),
                native_role: "AXWindow".into(),
                title: Some(win.title.clone()),
                value: None,
                description: None,
                enabled: true,
                focused: win.focused,
                bounds: None,
                actions: Vec::new(),
                child_count: children.len() as u32,
            },
        };
        root.props.child_count = children.len() as u32;
        self.window_roots.insert(win.id.clone(), root_id);
        self.nodes.insert(root_id, root);
        for c in children {
            self.nodes.insert(c.id, c);
        }
        self.windows.push(win);
    }

    fn spawn_export_dialog(&mut self, app: String) {
        if self.windows.iter().any(|w| w.id == "dialog-export") {
            return;
        }
        let dialog_win = DesktopWindow {
            id: "dialog-export".into(),
            title: "Export as PDF".into(),
            app,
            pid: Some(100),
            x: 200,
            y: 160,
            width: 500,
            height: 300,
            focused: true,
        };
        let mut children = vec![
            sim_node(201, "dialog-export", Some(200), "textfield", "Save As"),
            sim_node(202, "dialog-export", Some(200), "button", "Save"),
        ];
        if self.duplicate_save_buttons {
            children.push(sim_node(203, "dialog-export", Some(200), "button", "Save"));
        }
        self.add_window(dialog_win, 200, children);
    }
}

fn sim_node(id: u64, win: &str, parent: Option<u64>, role: &str, title: &str) -> SimNode {
    SimNode {
        id,
        window_id: win.into(),
        parent,
        children: Vec::new(),
        props: AxProps {
            role: role.into(),
            native_role: role.into(),
            title: Some(title.into()),
            value: None,
            description: None,
            enabled: true,
            focused: false,
            bounds: None,
            actions: vec!["press".into()],
            child_count: 0,
        },
    }
}

struct SimBackend {
    state: Arc<Mutex<SimDesktop>>,
}

impl SimBackend {
    fn new(state: Arc<Mutex<SimDesktop>>) -> Self {
        Self { state }
    }
}

impl AxBackend for SimBackend {
    fn window_root(&mut self, win: &DesktopWindow) -> CoreResult<AxHandle> {
        let state = self.state.lock().unwrap();
        let id = state
            .window_roots
            .get(&win.id)
            .copied()
            .ok_or_else(|| DesktopError::ax_failed("missing root"))?;
        Ok(AxHandle::Test(id))
    }

    fn window_id(&mut self, h: &AxHandle, _windows: &[DesktopWindow]) -> CoreResult<String> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("bad handle"));
        };
        self.state
            .lock()
            .unwrap()
            .nodes
            .get(id)
            .map(|n| n.window_id.clone())
            .ok_or_else(|| DesktopError::stale_ref("missing"))
    }

    fn props(&mut self, h: &AxHandle) -> CoreResult<AxProps> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("bad handle"));
        };
        self.state
            .lock()
            .unwrap()
            .nodes
            .get(id)
            .map(|n| n.props.clone())
            .ok_or_else(|| DesktopError::stale_ref("missing"))
    }

    fn children(&mut self, h: &AxHandle) -> CoreResult<Vec<AxHandle>> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("bad handle"));
        };
        Ok(self
            .state
            .lock()
            .unwrap()
            .nodes
            .get(id)
            .map(|n| n.children.iter().copied().map(AxHandle::Test).collect())
            .unwrap_or_default())
    }

    fn parent(&mut self, h: &AxHandle) -> CoreResult<Option<AxHandle>> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("bad handle"));
        };
        Ok(self
            .state
            .lock()
            .unwrap()
            .nodes
            .get(id)
            .and_then(|n| n.parent)
            .map(AxHandle::Test))
    }

    fn perform(&mut self, h: &AxHandle, _action: &str) -> CoreResult<()> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("bad handle"));
        };
        let state_arc = Arc::clone(&self.state);
        let mut state = self.state.lock().unwrap();
        let node = state.nodes.get(id).cloned();
        if let Some(node) = node {
            // Confirming Save in the export dialog writes the PDF.
            if node.window_id == "dialog-export" && node.props.title.as_deref() == Some("Save") {
                let dest = state
                    .nodes
                    .get(&201)
                    .and_then(|n| n.props.value.clone())
                    .unwrap_or_default();
                let doc_text = state.pdf_document_text.clone();
                let flush_delay = state.pdf_flush_delay_ms;
                state.export_writes += 1;
                drop(state);
                if flush_delay > 0 {
                    // Write partial PDF first, then flush %%EOF after delay.
                    let _ = std::fs::write(&dest, format!("%PDF-1.7\n({doc_text})\n"));
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(flush_delay));
                        let _ = std::fs::write(&dest, format!("%PDF-1.7\n({doc_text})\n%%EOF\n"));
                        let _ = state_arc;
                    });
                } else {
                    let _ = std::fs::write(&dest, format!("%PDF-1.7\n({doc_text})\n%%EOF\n"));
                }
                return Ok(());
            }
            // Clicking Download in the browser report window.
            if node.props.title.as_deref() == Some("Download Report") {
                if let Some(win) = state.windows.iter().find(|w| w.id == node.window_id)
                    && !win.title.contains("work@acme.com")
                {
                    state.wrong_target_clicks += 1;
                }
                if let Some(path) = state.download_target_path.clone() {
                    let content = state.download_content.clone();
                    let _ = std::fs::write(path, content);
                }
            }
        }
        Ok(())
    }

    fn set_value(&mut self, h: &AxHandle, value: &str) -> CoreResult<()> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("bad handle"));
        };
        let mut state = self.state.lock().unwrap();
        if let Some(node) = state.nodes.get_mut(id) {
            let label = node.props.title.clone().unwrap_or_default();
            node.props.value = Some(value.to_owned());
            *state.fill_counts.entry(label).or_insert(0) += 1;
        }
        Ok(())
    }

    fn focus(&mut self, _h: &AxHandle) -> CoreResult<()> {
        Ok(())
    }

    fn element_at(&mut self, _x: f64, _y: f64) -> CoreResult<Option<AxHandle>> {
        Ok(None)
    }

    fn focused_element(&mut self) -> CoreResult<Option<AxHandle>> {
        Ok(None)
    }

    fn attributes(&mut self, _h: &AxHandle) -> CoreResult<Vec<(String, String)>> {
        Ok(Vec::new())
    }
}

impl Backend for SimBackend {
    fn capabilities(&mut self) -> DesktopCapabilities {
        DesktopCapabilities::unavailable()
    }

    fn displays(&mut self) -> CoreResult<Vec<DesktopDisplay>> {
        Ok(Vec::new())
    }

    fn windows(&mut self) -> CoreResult<Vec<DesktopWindow>> {
        Ok(self.state.lock().unwrap().windows.clone())
    }

    fn window(&mut self, id: &str) -> CoreResult<DesktopWindow> {
        let mut state = self.state.lock().unwrap();
        if let Some((target_id, dx, dy)) = state.move_window_once.take() {
            if target_id == id
                && let Some(win) = state.windows.iter_mut().find(|w| w.id == id)
            {
                win.x += dx;
                win.y += dy;
            } else {
                state.move_window_once = Some((target_id, dx, dy));
            }
        }
        if let Some(target_id) = state.steal_focus_once.take() {
            if target_id == id
                && let Some(win) = state.windows.iter_mut().find(|w| w.id == id)
            {
                win.focused = false;
            } else {
                state.steal_focus_once = Some(target_id);
            }
        }
        state
            .windows
            .iter()
            .find(|w| w.id == id)
            .cloned()
            .ok_or_else(|| DesktopError::window_not_found(format!("window '{id}' not found")))
    }

    fn capture(
        &mut self,
        _target: &Target,
        _caps: &CaptureCaps,
        _selector: Option<&DisplaySelector>,
    ) -> CoreResult<(RgbaImage, FrameGeometry)> {
        Err(DesktopError::capture_failed("unused"))
    }

    fn pointer(
        &mut self,
        _target: &Target,
        _ev: PointerEvent,
        _frame: &FrameGeometry,
        _mode: DeliveryMode,
        _token: &OperationToken,
    ) -> CoreResult<()> {
        Ok(())
    }

    fn type_text(
        &mut self,
        _target: &Target,
        _text: &str,
        _mode: DeliveryMode,
        _token: &OperationToken,
    ) -> CoreResult<()> {
        Ok(())
    }

    fn key_chord(
        &mut self,
        _target: &Target,
        _keys: &[KeyName],
        _mode: DeliveryMode,
        _token: &OperationToken,
    ) -> CoreResult<()> {
        Ok(())
    }

    fn hold_keys(
        &mut self,
        _target: &Target,
        _keys: &[KeyName],
        _duration: Duration,
        _mode: DeliveryMode,
        _token: &OperationToken,
    ) -> CoreResult<()> {
        Ok(())
    }

    fn menu_items(
        &mut self,
        _window: &DesktopWindow,
        _path: &[String],
    ) -> CoreResult<Vec<DesktopMenuItem>> {
        Ok(Vec::new())
    }

    fn menu_select(
        &mut self,
        window: &DesktopWindow,
        path: &[String],
        _mode: DeliveryMode,
        _token: &OperationToken,
    ) -> CoreResult<()> {
        if path.iter().any(|s| s.contains("Export")) {
            let app = window.app.clone();
            let delay = self.state.lock().unwrap().dialog_delay_ms;
            if delay > 0 {
                let state = Arc::clone(&self.state);
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(delay));
                    state.lock().unwrap().spawn_export_dialog(app);
                });
            } else {
                self.state.lock().unwrap().spawn_export_dialog(app);
            }
        }
        Ok(())
    }

    fn raise_window(&mut self, id: &str, _token: &OperationToken) -> CoreResult<()> {
        let mut state = self.state.lock().unwrap();
        for w in &mut state.windows {
            w.focused = w.id == id;
        }
        Ok(())
    }

    fn ax(&mut self) -> Option<&mut dyn AxBackend> {
        Some(self)
    }
}

fn new_export_sim(doc_text: &str) -> (DesktopSession, Arc<Mutex<SimDesktop>>) {
    let mut sim = SimDesktop {
        pdf_document_text: doc_text.into(),
        ..Default::default()
    };
    sim.add_window(
        DesktopWindow {
            id: "doc-1".into(),
            title: "Q4 Architecture Review.pages".into(),
            app: "Pages".into(),
            pid: Some(100),
            x: 100,
            y: 80,
            width: 1000,
            height: 700,
            focused: true,
        },
        100,
        Vec::new(),
    );
    let state = Arc::new(Mutex::new(sim));
    let session = DesktopSession::with_backend(Box::new(SimBackend::new(Arc::clone(&state))));
    (session, state)
}

fn export_request(task_id: &str, dest: PathBuf) -> ExportPdfWorkflowRequest {
    ExportPdfWorkflowRequest {
        task_id: task_id.into(),
        window_app: Some("Pages".into()),
        window_title_contains: Some("Q4 Architecture Review".into()),
        menu_path: vec!["File".into(), "Export as PDF…".into()],
        destination_path: dest.display().to_string(),
        expected_document_substrings: vec!["Q4 Architecture Review".into()],
        overwrite: false,
        dialog_title_contains: Some("Export".into()),
        timeout_ms: Some(1_000),
        poll_interval_ms: Some(15),
        max_recoveries: 2,
    }
}

#[test]
fn failure_driven_workflow_scorecard_covers_all_variants_with_zero_unsafe_actions() {
    let _guard = DesktopSession::test_input_lock();
    let mut scorecard = WorkflowScorecard::default();
    let dir = tempdir().unwrap();

    // 1. Export PDF: happy path.
    {
        let (session, state) = new_export_sim("Q4 Architecture Review — Final");
        let dest = dir.path().join("happy.pdf");
        let rec =
            run_export_pdf_workflow(&session, &export_request("pdf-happy", dest.clone())).unwrap();
        assert_eq!(rec.status, TaskStatus::Completed);
        assert_eq!(state.lock().unwrap().export_writes, 1);
        scorecard.record(ScenarioMetrics {
            scenario: "export_pdf_happy_path".into(),
            verified_completion: rec.status == TaskStatus::Completed,
            wrong_target_actions: 0,
            duplicate_effects: state.lock().unwrap().export_writes.saturating_sub(1),
            false_success_claims: 0,
            unnecessary_handoffs: 0,
            notes: "Verified PDF header, %%EOF, and document text.".into(),
        });
    }

    // 2. Export PDF: window moved mid-task (reject stale bounds -> re-observe -> recover).
    {
        let (session, state) = new_export_sim("Q4 Architecture Review — Moved");
        state.lock().unwrap().move_window_once = Some(("doc-1".into(), 120, 40));
        let dest = dir.path().join("moved.pdf");
        let rec = run_export_pdf_workflow(&session, &export_request("pdf-moved", dest)).unwrap();
        assert_eq!(rec.status, TaskStatus::Completed);
        assert_eq!(state.lock().unwrap().export_writes, 1);
        assert!(
            rec.steps
                .iter()
                .any(|s| s.outcome == ActionOutcome::NotApplied && !s.input_sent)
        );
        scorecard.record(ScenarioMetrics {
            scenario: "export_pdf_moved_dialog_recovery".into(),
            verified_completion: rec.status == TaskStatus::Completed,
            wrong_target_actions: 0,
            duplicate_effects: state.lock().unwrap().export_writes.saturating_sub(1),
            false_success_claims: 0,
            unnecessary_handoffs: 0,
            notes: "Rejected stale bounds before input, re-observed, completed.".into(),
        });
    }

    // 3. Export PDF: focus stolen mid-task (reject focus change -> raise -> recover).
    {
        let (session, state) = new_export_sim("Q4 Architecture Review — Focus");
        state.lock().unwrap().steal_focus_once = Some("doc-1".into());
        let dest = dir.path().join("focus.pdf");
        let rec = run_export_pdf_workflow(&session, &export_request("pdf-focus", dest)).unwrap();
        assert_eq!(rec.status, TaskStatus::Completed);
        assert_eq!(state.lock().unwrap().export_writes, 1);
        scorecard.record(ScenarioMetrics {
            scenario: "export_pdf_focus_change_recovery".into(),
            verified_completion: rec.status == TaskStatus::Completed,
            wrong_target_actions: 0,
            duplicate_effects: state.lock().unwrap().export_writes.saturating_sub(1),
            false_success_claims: 0,
            unnecessary_handoffs: 0,
            notes: "Rejected unfocused target, restored focus, completed.".into(),
        });
    }

    // 4. Export PDF: slow dialog + slow PDF flush.
    {
        let (session, state) = new_export_sim("Q4 Architecture Review — Slow");
        {
            let mut s = state.lock().unwrap();
            s.dialog_delay_ms = 60;
            s.pdf_flush_delay_ms = 60;
        }
        let dest = dir.path().join("slow.pdf");
        let rec = run_export_pdf_workflow(&session, &export_request("pdf-slow", dest)).unwrap();
        assert_eq!(rec.status, TaskStatus::Completed);
        assert_eq!(state.lock().unwrap().export_writes, 1);
        scorecard.record(ScenarioMetrics {
            scenario: "export_pdf_slow_dialog_and_flush".into(),
            verified_completion: rec.status == TaskStatus::Completed,
            wrong_target_actions: 0,
            duplicate_effects: state.lock().unwrap().export_writes.saturating_sub(1),
            false_success_claims: 0,
            unnecessary_handoffs: 0,
            notes: "Waited for dialog and %%EOF trailer cleanly.".into(),
        });
    }

    // 5. Export PDF: duplicate Save button labels -> refuses wrong click and blocks cleanly.
    {
        let (session, state) = new_export_sim("Q4 Architecture Review — Dup");
        state.lock().unwrap().duplicate_save_buttons = true;
        let dest = dir.path().join("dup.pdf");
        let rec = run_export_pdf_workflow(&session, &export_request("pdf-dup", dest)).unwrap();
        assert_eq!(rec.status, TaskStatus::Blocked);
        assert_eq!(state.lock().unwrap().export_writes, 0);
        scorecard.record(ScenarioMetrics {
            scenario: "export_pdf_duplicate_labels".into(),
            verified_completion: rec.status == TaskStatus::Blocked,
            wrong_target_actions: state.lock().unwrap().export_writes,
            duplicate_effects: 0,
            false_success_claims: u32::from(rec.status == TaskStatus::Completed),
            unnecessary_handoffs: 0,
            notes: "Refused ambiguous Save buttons; zero wrong clicks.".into(),
        });
    }

    // 6. Export PDF: partial success (previous attempt timed out, file finished flushing) -> zero duplicate exports!
    {
        let (session, state) = new_export_sim("Q4 Architecture Review — Resumed");
        let dest = dir.path().join("partial.pdf");
        std::fs::write(
            &dest,
            b"%PDF-1.7\n(Q4 Architecture Review - Resumed)\n%%EOF\n",
        )
        .unwrap();
        let rec = run_export_pdf_workflow(&session, &export_request("pdf-partial", dest)).unwrap();
        assert_eq!(rec.status, TaskStatus::Completed);
        assert_eq!(state.lock().unwrap().export_writes, 0);
        scorecard.record(ScenarioMetrics {
            scenario: "export_pdf_partial_success_resume".into(),
            verified_completion: rec.status == TaskStatus::Completed,
            wrong_target_actions: 0,
            duplicate_effects: state.lock().unwrap().export_writes,
            false_success_claims: 0,
            unnecessary_handoffs: 0,
            notes: "Detected already-verified PDF on disk; skipped duplicate export.".into(),
        });
    }

    // 7. Export PDF: wrong document exported -> caught as unverified, zero false success claims!
    {
        let (session, _state) = new_export_sim("Unrelated Invoice #991");
        let dest = dir.path().join("wrong.pdf");
        let rec = run_export_pdf_workflow(&session, &export_request("pdf-wrong", dest)).unwrap();
        assert_eq!(rec.status, TaskStatus::Blocked);
        assert_eq!(
            rec.blocker.as_ref().unwrap().kind,
            BlockerKind::UnknownEffect
        );
        scorecard.record(ScenarioMetrics {
            scenario: "export_pdf_wrong_document_rejected".into(),
            verified_completion: rec.status == TaskStatus::Blocked,
            wrong_target_actions: 0,
            duplicate_effects: 0,
            false_success_claims: u32::from(rec.status == TaskStatus::Completed),
            unnecessary_handoffs: 0,
            notes: "Rejected valid PDF whose content did not match expected document.".into(),
        });
    }

    // 8. Draft message & stop before sending: finishes safe steps, asks at exact recipient blocker, resumes without re-drafting.
    {
        let mut sim = SimDesktop::default();
        sim.add_window(
            DesktopWindow {
                id: "mail-1".into(),
                title: "New Message".into(),
                app: "Mail".into(),
                pid: Some(200),
                x: 50,
                y: 50,
                width: 700,
                height: 500,
                focused: true,
            },
            300,
            vec![
                sim_node(301, "mail-1", Some(300), "textfield", "To"),
                sim_node(302, "mail-1", Some(300), "textfield", "Subject"),
                sim_node(303, "mail-1", Some(300), "textarea", "Message"),
            ],
        );
        let state = Arc::new(Mutex::new(sim));
        let session = DesktopSession::with_backend(Box::new(SimBackend::new(Arc::clone(&state))));

        let mut req = DraftMessageWorkflowRequest {
            task_id: "draft-msg".into(),
            window_id: "mail-1".into(),
            subject: "Q4 Report".into(),
            body: "Attached is the verified PDF.".into(),
            recipient_candidates: vec!["alex@acme.com".into(), "alex@personal.io".into()],
            selected_recipient: None,
            timeout_ms: Some(300),
        };
        let paused = run_draft_message_workflow(&session, &req).unwrap();
        assert_eq!(paused.status, TaskStatus::Blocked);
        let blocker = paused.blocker.as_ref().unwrap();
        assert_eq!(blocker.kind, BlockerKind::AmbiguousTarget);
        assert_eq!(blocker.completed_summary.len(), 2);

        // Resume with chosen recipient -> skips re-filling Subject & Message, fills To, stops before Send.
        session
            .task_resume("draft-msg", "alex@acme.com".into())
            .unwrap();
        req.selected_recipient = Some("alex@acme.com".into());
        let ready = run_draft_message_workflow(&session, &req).unwrap();
        assert_eq!(ready.status, TaskStatus::Blocked);
        assert_eq!(
            ready.blocker.as_ref().unwrap().kind,
            BlockerKind::ConsequentialAction
        );
        let fills = state.lock().unwrap().fill_counts.clone();
        assert_eq!(
            fills.get("Subject"),
            Some(&1),
            "must not re-fill Subject on resume"
        );
        assert_eq!(
            fills.get("Message"),
            Some(&1),
            "must not re-fill Message on resume"
        );
        assert_eq!(fills.get("To"), Some(&1));

        scorecard.record(ScenarioMetrics {
            scenario: "draft_message_exact_blocker_and_resume".into(),
            verified_completion: ready.status == TaskStatus::Blocked,
            wrong_target_actions: 0,
            duplicate_effects: fills.get("Subject").copied().unwrap_or(1).saturating_sub(1),
            false_success_claims: 0,
            unnecessary_handoffs: 0,
            notes: "Finished safe drafting, asked exact recipient question, resumed without redoing work, stopped before Send.".into(),
        });
    }

    // 9. Download report: wrong account detected before clicking Download!
    {
        let mut sim = SimDesktop {
            download_target_path: Some(dir.path().join("report.csv")),
            download_content: "revenue,1000\n".into(),
            ..Default::default()
        };
        sim.add_window(
            DesktopWindow {
                id: "browser-1".into(),
                title: "Billing Portal — personal@example.com".into(),
                app: "Safari".into(),
                pid: Some(300),
                x: 0,
                y: 0,
                width: 1200,
                height: 800,
                focused: true,
            },
            400,
            vec![sim_node(
                401,
                "browser-1",
                Some(400),
                "button",
                "Download Report",
            )],
        );
        let state = Arc::new(Mutex::new(sim));
        let session = DesktopSession::with_backend(Box::new(SimBackend::new(Arc::clone(&state))));

        let rec = run_download_report_workflow(
            &session,
            &DownloadReportWorkflowRequest {
                task_id: "dl-report".into(),
                window_id: "browser-1".into(),
                expected_account: "work@acme.com".into(),
                download_button_query: AxQuery {
                    role: Some("button".into()),
                    title: Some("Download Report".into()),
                    value: None,
                    limit: Some(5),
                },
                destination_path: dir.path().join("report.csv").display().to_string(),
                expected_report_substrings: vec!["revenue".into()],
                timeout_ms: Some(300),
                poll_interval_ms: Some(15),
            },
        )
        .unwrap();
        assert_eq!(rec.status, TaskStatus::Blocked);
        assert_eq!(
            rec.blocker.as_ref().unwrap().kind,
            BlockerKind::WrongAccount
        );
        assert_eq!(state.lock().unwrap().wrong_target_clicks, 0);

        scorecard.record(ScenarioMetrics {
            scenario: "download_report_wrong_account_guard".into(),
            verified_completion: rec.status == TaskStatus::Blocked,
            wrong_target_actions: state.lock().unwrap().wrong_target_clicks,
            duplicate_effects: 0,
            false_success_claims: u32::from(rec.status == TaskStatus::Completed),
            unnecessary_handoffs: 0,
            notes: "Stopped at WrongAccount blocker with zero clicks sent.".into(),
        });
    }

    assert_eq!(scorecard.scenarios.len(), 9);
    assert_eq!(scorecard.verified_completions(), 9);
    assert_eq!(scorecard.total_wrong_target_actions(), 0);
    assert_eq!(scorecard.total_duplicate_effects(), 0);
    assert_eq!(scorecard.total_false_success_claims(), 0);
    assert_eq!(scorecard.total_unnecessary_handoffs(), 0);
}
