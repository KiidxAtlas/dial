use std::collections::HashMap;
use std::sync::{Arc, Mutex};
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

#[derive(Clone)]
struct FakeNode {
    id: u64,
    window_id: String,
    parent: Option<u64>,
    children: Vec<u64>,
    props: AxProps,
}

#[derive(Default)]
struct FakeState {
    windows: Vec<DesktopWindow>,
    nodes: HashMap<u64, FakeNode>,
    window_roots: HashMap<String, u64>,
    performed: Vec<(u64, String)>,
    set_values: Vec<(u64, String)>,
    menu_selected: Vec<(String, Vec<String>)>,
    on_perform_update_title: Option<(u64, String, String)>,
}

struct FakeBackend {
    state: Arc<Mutex<FakeState>>,
}

impl FakeBackend {
    fn new(state: Arc<Mutex<FakeState>>) -> Self {
        Self { state }
    }
}

impl AxBackend for FakeBackend {
    fn window_root(&mut self, win: &DesktopWindow) -> CoreResult<AxHandle> {
        let state = self.state.lock().unwrap();
        let root = state
            .window_roots
            .get(&win.id)
            .copied()
            .ok_or_else(|| DesktopError::ax_failed("no root"))?;
        Ok(AxHandle::Test(root))
    }

    fn window_id(&mut self, h: &AxHandle, _windows: &[DesktopWindow]) -> CoreResult<String> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("unexpected handle"));
        };
        let state = self.state.lock().unwrap();
        state
            .nodes
            .get(id)
            .map(|n| n.window_id.clone())
            .ok_or_else(|| DesktopError::stale_ref("missing node"))
    }

    fn props(&mut self, h: &AxHandle) -> CoreResult<AxProps> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("unexpected handle"));
        };
        let state = self.state.lock().unwrap();
        state
            .nodes
            .get(id)
            .map(|n| n.props.clone())
            .ok_or_else(|| DesktopError::stale_ref("missing node"))
    }

    fn children(&mut self, h: &AxHandle) -> CoreResult<Vec<AxHandle>> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("unexpected handle"));
        };
        let state = self.state.lock().unwrap();
        Ok(state
            .nodes
            .get(id)
            .map(|n| n.children.iter().copied().map(AxHandle::Test).collect())
            .unwrap_or_default())
    }

    fn parent(&mut self, h: &AxHandle) -> CoreResult<Option<AxHandle>> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("unexpected handle"));
        };
        let state = self.state.lock().unwrap();
        Ok(state
            .nodes
            .get(id)
            .and_then(|n| n.parent)
            .map(AxHandle::Test))
    }

    fn perform(&mut self, h: &AxHandle, action: &str) -> CoreResult<()> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("unexpected handle"));
        };
        let mut state = self.state.lock().unwrap();
        state.performed.push((*id, action.to_owned()));
        if let Some((target_id, win_id, new_title)) = state.on_perform_update_title.clone()
            && target_id == *id
            && let Some(win) = state.windows.iter_mut().find(|w| w.id == win_id)
        {
            win.title = new_title;
        }
        Ok(())
    }

    fn set_value(&mut self, h: &AxHandle, value: &str) -> CoreResult<()> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("unexpected handle"));
        };
        let mut state = self.state.lock().unwrap();
        state.set_values.push((*id, value.to_owned()));
        if let Some(node) = state.nodes.get_mut(id) {
            node.props.value = Some(value.to_owned());
        }
        Ok(())
    }

    fn focus(&mut self, h: &AxHandle) -> CoreResult<()> {
        let AxHandle::Test(id) = h else {
            return Err(DesktopError::ax_failed("unexpected handle"));
        };
        let mut state = self.state.lock().unwrap();
        if let Some(node) = state.nodes.get_mut(id) {
            node.props.focused = true;
        }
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

impl Backend for FakeBackend {
    fn capabilities(&mut self) -> DesktopCapabilities {
        DesktopCapabilities::unavailable()
    }

    fn displays(&mut self) -> CoreResult<Vec<DesktopDisplay>> {
        Ok(Vec::new())
    }

    fn windows(&mut self) -> CoreResult<Vec<DesktopWindow>> {
        Ok(self.state.lock().unwrap().windows.clone())
    }

    fn capture(
        &mut self,
        _target: &Target,
        _caps: &CaptureCaps,
        _selector: Option<&DisplaySelector>,
    ) -> CoreResult<(RgbaImage, FrameGeometry)> {
        Err(DesktopError::capture_failed("not used"))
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
        self.state
            .lock()
            .unwrap()
            .menu_selected
            .push((window.id.clone(), path.to_vec()));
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

fn sample_window(id: &str, x: i32, y: i32, focused: bool) -> DesktopWindow {
    DesktopWindow {
        id: id.into(),
        title: "Spec.md".into(),
        app: "Pages".into(),
        pid: Some(42),
        x,
        y,
        width: 800,
        height: 600,
        focused,
    }
}

fn node(
    id: u64,
    win: &str,
    parent: Option<u64>,
    role: &str,
    title: &str,
    enabled: bool,
) -> FakeNode {
    FakeNode {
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
            enabled,
            focused: false,
            selected: None,
            bounds: None,
            actions: vec!["press".into()],
            child_count: 0,
        },
    }
}

fn make_session_with_button(
    win: DesktopWindow,
    buttons: Vec<FakeNode>,
) -> (DesktopSession, Arc<Mutex<FakeState>>) {
    let mut state = FakeState::default();
    let win_id = win.id.clone();
    state.windows.push(win);
    let mut root = node(1, &win_id, None, "window", "Spec.md", true);
    root.children = buttons.iter().map(|b| b.id).collect();
    root.props.child_count = buttons.len() as u32;
    state.window_roots.insert(win_id, 1);
    state.nodes.insert(1, root);
    for b in buttons {
        state.nodes.insert(b.id, b);
    }
    let state = Arc::new(Mutex::new(state));
    let session = DesktopSession::with_backend(Box::new(FakeBackend::new(Arc::clone(&state))));
    (session, state)
}

#[test]
fn verified_action_requires_known_matching_owner_when_pinned() {
    for pid in [Some(42), Some(43), None] {
        let mut win = sample_window("w1", 0, 0, true);
        win.pid = pid;
        let (session, _) = make_session_with_button(win, vec![]);
        let pre = ActionPrecondition {
            expected_pid: Some(42),
            ..Default::default()
        };
        let result = check_window_precondition(&session, "fill", "w1", Some(&pre));
        if pid == Some(42) {
            assert!(result.is_ok());
        } else {
            assert_eq!(
                result.unwrap_err().stale_reason,
                Some(StaleReason::AppChanged)
            );
        }
    }
}

#[test]
fn verified_press_rejects_moved_dialog_before_sending_input() {
    let win = sample_window("w1", 250, 120, true);
    let btn = node(2, "w1", Some(1), "button", "Export", true);
    let (session, state) = make_session_with_button(win, vec![btn]);

    let result = verified_press(
        &session,
        &VerifiedPressRequest {
            target: "w1".into(),
            element_ref: None,
            element_query: Some(AxQuery {
                role: Some("button".into()),
                title: Some("Export".into()),
                value: None,
                limit: Some(5),
            }),
            menu_path: None,
            key_chord: None,
            takeover: None,
            precondition: Some(ActionPrecondition {
                window_id: Some("w1".into()),
                // Expected x=100, but actual window moved to x=250.
                expected_bounds: Some(BoundsCheck {
                    x: 100,
                    y: 120,
                    width: 800,
                    height: 600,
                    tolerance_px: Some(2),
                }),
                require_focused: Some(true),
                ..Default::default()
            }),
            expect: ExpectedResult {
                window_title_contains: Some("Exported".into()),
                timeout_ms: Some(100),
                ..Default::default()
            },
        },
    );

    assert_eq!(result.outcome, ActionOutcome::NotApplied);
    assert_eq!(result.stale_reason, Some(StaleReason::WindowMoved));
    assert!(!result.input_sent);
    assert!(state.lock().unwrap().performed.is_empty());
}

#[test]
fn verified_press_rejects_focus_change_and_ambiguous_targets_before_input() {
    // 1. Focus changed.
    let win = sample_window("w1", 100, 100, false);
    let btn = node(2, "w1", Some(1), "button", "Export", true);
    let (session, state) = make_session_with_button(win, vec![btn]);

    let focus_res = verified_press(
        &session,
        &VerifiedPressRequest {
            target: "w1".into(),
            element_ref: None,
            element_query: Some(AxQuery {
                role: Some("button".into()),
                title: Some("Export".into()),
                value: None,
                limit: Some(5),
            }),
            menu_path: None,
            key_chord: None,
            takeover: None,
            precondition: Some(ActionPrecondition {
                require_focused: Some(true),
                ..Default::default()
            }),
            expect: ExpectedResult {
                window_title_contains: Some("Exported".into()),
                timeout_ms: Some(100),
                ..Default::default()
            },
        },
    );
    assert_eq!(focus_res.outcome, ActionOutcome::NotApplied);
    assert_eq!(focus_res.stale_reason, Some(StaleReason::FocusChanged));
    assert!(!focus_res.input_sent);
    assert!(state.lock().unwrap().performed.is_empty());

    // 2. Duplicate labels (ambiguous target).
    let win2 = sample_window("w2", 100, 100, true);
    let b1 = node(2, "w2", Some(1), "button", "Export", true);
    let b2 = node(3, "w2", Some(1), "button", "Export", true);
    let (session2, state2) = make_session_with_button(win2, vec![b1, b2]);

    let ambig_res = verified_press(
        &session2,
        &VerifiedPressRequest {
            target: "w2".into(),
            element_ref: None,
            element_query: Some(AxQuery {
                role: Some("button".into()),
                title: Some("Export".into()),
                value: None,
                limit: Some(5),
            }),
            menu_path: None,
            key_chord: None,
            takeover: None,
            precondition: None,
            expect: ExpectedResult {
                window_title_contains: Some("Exported".into()),
                timeout_ms: Some(100),
                ..Default::default()
            },
        },
    );
    assert_eq!(ambig_res.outcome, ActionOutcome::NotApplied);
    assert_eq!(ambig_res.stale_reason, Some(StaleReason::AmbiguousTarget));
    assert!(!ambig_res.input_sent);
    assert!(state2.lock().unwrap().performed.is_empty());
}

#[test]
fn verified_press_returns_verified_on_confirmed_change_and_unknown_on_timeout() {
    let _guard = DesktopSession::test_input_lock();
    let win = sample_window("w1", 100, 100, true);
    let btn = node(2, "w1", Some(1), "button", "Export", true);
    let (session, state) = make_session_with_button(win, vec![btn]);
    state.lock().unwrap().on_perform_update_title =
        Some((2, "w1".into(), "Spec.md — Exported".into()));

    let ok_res = verified_press(
        &session,
        &VerifiedPressRequest {
            target: "w1".into(),
            element_ref: None,
            element_query: Some(AxQuery {
                role: Some("button".into()),
                title: Some("Export".into()),
                value: None,
                limit: Some(5),
            }),
            menu_path: None,
            key_chord: None,
            takeover: None,
            precondition: Some(ActionPrecondition {
                require_focused: Some(true),
                ..Default::default()
            }),
            expect: ExpectedResult {
                window_title_contains: Some("Exported".into()),
                timeout_ms: Some(200),
                poll_interval_ms: Some(10),
                ..Default::default()
            },
        },
    );
    assert_eq!(ok_res.outcome, ActionOutcome::Verified);
    assert!(ok_res.input_sent);

    // If postcondition never happens, input_sent is true and outcome is Unknown (never Verified).
    let unknown_res = verified_press(
        &session,
        &VerifiedPressRequest {
            target: "w1".into(),
            element_ref: None,
            element_query: Some(AxQuery {
                role: Some("button".into()),
                title: Some("Export".into()),
                value: None,
                limit: Some(5),
            }),
            menu_path: None,
            key_chord: None,
            takeover: None,
            precondition: None,
            expect: ExpectedResult {
                window_title_contains: Some("NeverAppears".into()),
                timeout_ms: Some(60),
                poll_interval_ms: Some(10),
                ..Default::default()
            },
        },
    );
    assert_eq!(unknown_res.outcome, ActionOutcome::Unknown);
    assert!(unknown_res.input_sent);
}

#[test]
fn verification_wait_backs_off_only_by_default_and_respects_remaining_time() {
    let ms = Duration::from_millis;
    for (interval, expected) in [
        (None, [10, 20, 40, 80, 100, 100]),
        (Some(25), [25; 6]),
        (Some(0), [10; 6]),
        (Some(u64::MAX), [1_000; 6]),
    ] {
        let mut wait = VerificationWait::new(ms(10_000), interval);
        let mut now = wait.deadline - ms(10_000);
        for delay in expected {
            assert_eq!(wait.next_delay(now), Some(ms(delay)), "{interval:?}");
            now += ms(delay);
        }
        assert_eq!(wait.next_delay(wait.deadline - ms(3)), Some(ms(3)));
        assert_eq!(wait.next_delay(wait.deadline), None);
    }
}

#[test]
fn verification_wait_stops_on_cancel_even_if_a_new_generation_is_available() {
    let (session, _) = make_session_with_button(sample_window("w1", 0, 0, true), vec![]);
    let admitted = session.admit();
    let mut wait = VerificationWait::new(Duration::from_secs(3), None);
    session.cancel();
    assert!(session.check_admission().is_ok());
    let err = wait.retry(&admitted, || "timeout".into()).unwrap_err();
    assert!(err.contains("cancelled"), "{err}");
}

#[test]
fn verified_fill_reads_back_live_value() {
    let _guard = DesktopSession::test_input_lock();
    let win = sample_window("w1", 100, 100, true);
    let field = node(2, "w1", Some(1), "textfield", "Save As", true);
    let (session, _state) = make_session_with_button(win, vec![field]);

    let res = verified_fill(
        &session,
        &VerifiedFillRequest {
            target: "w1".into(),
            element_ref: None,
            element_query: Some(AxQuery {
                role: Some("textfield".into()),
                title: Some("Save As".into()),
                value: None,
                limit: Some(5),
            }),
            value: "project/report.pdf".into(),
            use_keyboard: Some(false),
            takeover: None,
            precondition: Some(ActionPrecondition {
                require_focused: Some(true),
                ..Default::default()
            }),
            expect: None,
        },
    );
    assert_eq!(res.outcome, ActionOutcome::Verified);
    assert!(res.input_sent);
    assert_eq!(
        res.postcondition_evidence.unwrap()["element"]["value"],
        "project/report.pdf"
    );
}

#[test]
fn verify_file_on_disk_validates_pdf_header_eof_and_document_identity() {
    let dir = tempdir().unwrap();
    let pdf_path = dir.path().join("report.pdf");

    // Not a PDF.
    std::fs::write(&pdf_path, b"not a pdf at all").unwrap();
    let spec = FileVerificationSpec {
        format: FileFormat::Pdf,
        min_bytes: Some(10),
        must_be_newer_than_ms: None,
        must_be_newer_than_start: Some(false),
        expected_text_substrings: vec!["Q4 Architecture".into()],
    };
    assert!(matches!(
        verify_file_on_disk(&pdf_path, &spec),
        FileCheckOutcome::Mismatch(_)
    ));

    // Truncated PDF (missing %%EOF) -> Pending (still flushing).
    std::fs::write(&pdf_path, b"%PDF-1.7\n(Q4 Architecture)").unwrap();
    assert!(matches!(
        verify_file_on_disk(&pdf_path, &spec),
        FileCheckOutcome::Pending(_)
    ));

    // Valid PDF but wrong document text -> Mismatch.
    std::fs::write(&pdf_path, b"%PDF-1.7\n(Wrong Document)\n%%EOF\n").unwrap();
    assert!(matches!(
        verify_file_on_disk(&pdf_path, &spec),
        FileCheckOutcome::Mismatch(_)
    ));

    // Valid PDF matching document identity -> Verified.
    std::fs::write(&pdf_path, b"%PDF-1.7\n(Q4 Architecture Review)\n%%EOF\n").unwrap();
    assert!(matches!(
        verify_file_on_disk(&pdf_path, &spec),
        FileCheckOutcome::Verified(_)
    ));
}

#[test]
fn verified_save_export_skips_duplicate_when_verified_pdf_already_exists() {
    let dir = tempdir().unwrap();
    let pdf_path = dir.path().join("existing.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.7\n(Design Doc)\n%%EOF\n").unwrap();

    let win = sample_window("w1", 100, 100, true);
    let (session, state) = make_session_with_button(win, Vec::new());

    let res = verified_save_export(
        &session,
        &VerifiedSaveExportRequest {
            target: "w1".into(),
            precondition: None,
            trigger_menu_path: Some(vec!["File".into(), "Export as PDF…".into()]),
            trigger_button_ref: None,
            trigger_button_query: None,
            trigger_key_chord: None,
            destination_path: pdf_path.display().to_string(),
            overwrite: Some(false),
            check_existing_first: Some(true),
            dialog_window_filter: None,
            dialog_filename_query: None,
            dialog_confirm_query: None,
            takeover: None,
            verify: FileVerificationSpec {
                format: FileFormat::Pdf,
                min_bytes: Some(16),
                must_be_newer_than_ms: None,
                must_be_newer_than_start: Some(true),
                expected_text_substrings: vec!["Design Doc".into()],
            },
            timeout_ms: Some(200),
            poll_interval_ms: Some(10),
        },
    );

    assert_eq!(res.outcome, ActionOutcome::Verified);
    assert!(!res.input_sent, "must not trigger duplicate export");
    assert!(state.lock().unwrap().menu_selected.is_empty());
}

#[test]
fn verified_press_checks_exact_ref_once_even_when_sibling_has_expected_value() {
    let _guard = DesktopSession::test_input_lock();
    let win = sample_window("w1", 0, 0, true);
    let mut tab = node(2, "w1", Some(1), "tab", "Example", true);
    tab.props.value = Some("1".into());
    tab.props.selected = Some(true);
    let duplicate = node(3, "w1", Some(1), "tab", "Example", true);
    let (session, state) = make_session_with_button(win, vec![tab, duplicate]);
    let nodes = session
        .ax_query(
            "w1".into(),
            AxQuery {
                role: Some("tab".into()),
                ..Default::default()
            },
        )
        .unwrap();
    for (index, outcome) in [ActionOutcome::Verified, ActionOutcome::Unknown]
        .into_iter()
        .enumerate()
    {
        let req: VerifiedPressRequest = serde_json::from_value(json!({
            "target":"w1", "elementRef":nodes[index].ref_,
            "expect":{"elementValueEquals":"1", "selected":true, "timeoutMs":50}
        }))
        .unwrap();
        let result = verified_press(&session, &req);
        assert_eq!(result.outcome, outcome, "{result:?}");
        assert!(result.input_sent);
    }
    assert_eq!(
        state.lock().unwrap().performed,
        vec![(2, "press".to_string()), (3, "press".to_string())]
    );
}
