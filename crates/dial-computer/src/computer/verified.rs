//! Verified desktop action primitive (`observe -> resolve -> act -> verify`).
//!
//! Every verified action checks explicit preconditions (window existence, bounds,
//! focus, title, and unambiguous enabled element targets) before dispatching
//! native input, then checks fresh postcondition evidence and returns a typed
//! [`ActionOutcome`]: `verified`, `not_applied`, or `unknown`.

use dial_core::runtime::clock::unix_millis as now_epoch_ms;
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::computer::desktop::{
    AxNode, AxQuery, DesktopSession, DesktopWindow, MenuSelectOptions, PointerOptions,
};
use crate::computer::system1::{
    AxHeuristicWorldModel, DesktopOverlayState, OverlayMode, emit_global_overlay,
};
use crate::computer::trajectory::{
    AxDelta, CompactAxNode, RecordedAction, Rect, TRAJECTORY_SCHEMA_VERSION, TrajectoryRecord,
    TrajectoryRecorder, UiStateSnapshot,
};

const DEFAULT_BOUNDS_TOLERANCE_PX: u32 = 2;
const DEFAULT_TIMEOUT_MS: u64 = 3_000;
const MIN_TIMEOUT_MS: u64 = 50;
const MAX_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_POLL_CAP_MS: u64 = 100;
const MIN_POLL_MS: u64 = 10;
const MAX_POLL_MS: u64 = 1_000;
const PDF_HEADER: &[u8] = b"%PDF-";
const PDF_EOF_MARKER: &[u8] = b"%%EOF";
const PDF_EOF_SCAN_TAIL: usize = 1024;
const MAX_VERIFY_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// Typed result of a verified action: distinguishes confirmed effects,
/// pre-dispatch rejections (no input sent), and uncertain post-dispatch states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionOutcome {
    /// Precondition passed, action ran, and postcondition was positively confirmed.
    Verified,
    /// Action was rejected before sending input (stale target, focus change, etc.).
    NotApplied,
    /// Input was dispatched (or started), but the postcondition was not confirmed.
    /// Callers must inspect live state before retrying to avoid duplicate effects.
    Unknown,
}

/// Specific reason an action was rejected before sending input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StaleReason {
    WindowMissing,
    WindowMoved,
    FocusChanged,
    TitleChanged,
    AppChanged,
    ElementStale,
    ElementDisabled,
    AmbiguousTarget,
    PreconditionFailed,
    DestinationConflict,
}

/// Expected window or dialog geometry used to reject stale targets before input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundsCheck {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub tolerance_px: Option<u32>,
}

impl BoundsCheck {
    pub fn matches(&self, window: &DesktopWindow) -> bool {
        let tol = i64::from(self.tolerance_px.unwrap_or(DEFAULT_BOUNDS_TOLERANCE_PX));
        (i64::from(self.x) - i64::from(window.x)).abs() <= tol
            && (i64::from(self.y) - i64::from(window.y)).abs() <= tol
            && (i64::from(self.width) - i64::from(window.width)).abs() <= tol
            && (i64::from(self.height) - i64::from(window.height)).abs() <= tol
    }
}

/// Explicit precondition checked against fresh live state before sending input.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionPrecondition {
    pub window_id: Option<String>,
    pub expected_pid: Option<u32>,
    pub expected_bounds: Option<BoundsCheck>,
    pub require_focused: Option<bool>,
    pub expected_title_contains: Option<String>,
    pub expected_app_contains: Option<String>,
    pub expected_element_role: Option<String>,
    pub expected_element_title: Option<String>,
    pub require_element_enabled: Option<bool>,
}

/// Expected file format for post-save/export verification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileFormat {
    #[default]
    Any,
    Pdf,
}

/// Verification rules for a saved or exported file on disk.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileVerificationSpec {
    #[serde(default)]
    pub format: FileFormat,
    pub min_bytes: Option<u64>,
    pub must_be_newer_than_ms: Option<u64>,
    pub must_be_newer_than_start: Option<bool>,
    #[serde(default)]
    pub expected_text_substrings: Vec<String>,
}

/// Observable postcondition polled after an action is dispatched.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpectedResult {
    pub window_title_contains: Option<String>,
    pub dialog_title_contains: Option<String>,
    pub element_query: Option<AxQuery>,
    pub element_present: Option<bool>,
    pub element_absent: Option<bool>,
    pub element_value_equals: Option<String>,
    pub element_focused: Option<bool>,
    pub selected: Option<bool>,
    pub file_path: Option<String>,
    pub file_verify: Option<FileVerificationSpec>,
    pub timeout_ms: Option<u64>,
    pub poll_interval_ms: Option<u64>,
}

impl ExpectedResult {
    fn has_any_assertion(&self) -> bool {
        self.window_title_contains.is_some()
            || self.dialog_title_contains.is_some()
            || self.element_query.is_some()
            || self.file_path.is_some()
    }

    fn matches_node(&self, node: &AxNode) -> bool {
        self.element_value_equals
            .as_deref()
            .is_none_or(|value| node.value.as_deref() == Some(value))
            && self
                .element_focused
                .is_none_or(|focused| node.focused == focused)
            && self
                .selected
                .is_none_or(|selected| node.selected == Some(selected))
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(
            self.timeout_ms
                .unwrap_or(DEFAULT_TIMEOUT_MS)
                .clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS),
        )
    }
}

/// Probe immediately, then retry quickly for local UI changes and less often
/// during longer waits. An explicit poll interval still requests a fixed cadence.
struct VerificationWait {
    deadline: Instant,
    delay: Duration,
    cap: Duration,
}

impl VerificationWait {
    fn new(timeout: Duration, interval_ms: Option<u64>) -> Self {
        let fixed = interval_ms.map(|ms| ms.clamp(MIN_POLL_MS, MAX_POLL_MS));
        Self {
            deadline: Instant::now() + timeout,
            delay: Duration::from_millis(fixed.unwrap_or(MIN_POLL_MS)),
            cap: Duration::from_millis(fixed.unwrap_or(DEFAULT_POLL_CAP_MS)),
        }
    }

    fn next_delay(&mut self, now: Instant) -> Option<Duration> {
        let remaining = self.deadline.saturating_duration_since(now);
        let delay = remaining.min(self.delay);
        self.delay = (self.delay * 2).min(self.cap);
        (!delay.is_zero()).then_some(delay)
    }

    fn retry(
        &mut self,
        session: &DesktopSession,
        timeout: impl FnOnce() -> String,
    ) -> Result<(), String> {
        let delay = self.next_delay(Instant::now()).ok_or_else(timeout)?;
        session
            .operation_token()
            .wait(delay)
            .map_err(|e| e.to_string())
    }
}

/// Request for a verified `press` action (AX button/control, native menu item, or key chord).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedPressRequest {
    pub target: String,
    pub element_ref: Option<String>,
    pub element_query: Option<AxQuery>,
    pub menu_path: Option<Vec<String>>,
    pub key_chord: Option<Vec<String>>,
    pub takeover: Option<bool>,
    pub precondition: Option<ActionPrecondition>,
    #[serde(default)]
    pub expect: ExpectedResult,
}

/// Request for a verified `fill` action on a text field or input control.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedFillRequest {
    pub target: String,
    pub element_ref: Option<String>,
    pub element_query: Option<AxQuery>,
    pub value: String,
    pub use_keyboard: Option<bool>,
    pub takeover: Option<bool>,
    pub precondition: Option<ActionPrecondition>,
    pub expect: Option<ExpectedResult>,
}

/// Filter for locating a Save/Export dialog window when it opens as a separate window.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogWindowFilter {
    pub app: Option<String>,
    pub title_contains: Option<String>,
}

/// Request for a verified `save`/`export` action with disk verification and duplicate-export guard.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedSaveExportRequest {
    pub target: String,
    pub precondition: Option<ActionPrecondition>,
    pub trigger_menu_path: Option<Vec<String>>,
    pub trigger_button_ref: Option<String>,
    pub trigger_button_query: Option<AxQuery>,
    pub trigger_key_chord: Option<Vec<String>>,
    pub destination_path: String,
    pub overwrite: Option<bool>,
    pub check_existing_first: Option<bool>,
    pub dialog_window_filter: Option<DialogWindowFilter>,
    pub dialog_filename_query: Option<AxQuery>,
    pub dialog_confirm_query: Option<AxQuery>,
    pub takeover: Option<bool>,
    #[serde(default)]
    pub verify: FileVerificationSpec,
    pub timeout_ms: Option<u64>,
    pub poll_interval_ms: Option<u64>,
}

/// Structured result returned by every verified action.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedActionResult {
    pub outcome: ActionOutcome,
    pub action: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<StaleReason>,
    pub input_sent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precondition_evidence: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postcondition_evidence: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_hint: Option<String>,
}

impl VerifiedActionResult {
    fn not_applied(
        action: &str,
        stale_reason: StaleReason,
        reason: impl Into<String>,
        precondition_evidence: Option<Value>,
        recovery_hint: impl Into<String>,
    ) -> Self {
        Self {
            outcome: ActionOutcome::NotApplied,
            action: action.to_owned(),
            reason: reason.into(),
            stale_reason: Some(stale_reason),
            input_sent: false,
            precondition_evidence,
            postcondition_evidence: None,
            recovery_hint: Some(recovery_hint.into()),
        }
    }

    fn verified(
        action: &str,
        reason: impl Into<String>,
        input_sent: bool,
        precondition_evidence: Option<Value>,
        postcondition_evidence: Option<Value>,
    ) -> Self {
        Self {
            outcome: ActionOutcome::Verified,
            action: action.to_owned(),
            reason: reason.into(),
            stale_reason: None,
            input_sent,
            precondition_evidence,
            postcondition_evidence,
            recovery_hint: None,
        }
    }

    fn unknown(
        action: &str,
        reason: impl Into<String>,
        precondition_evidence: Option<Value>,
        postcondition_evidence: Option<Value>,
        recovery_hint: impl Into<String>,
    ) -> Self {
        Self {
            outcome: ActionOutcome::Unknown,
            action: action.to_owned(),
            reason: reason.into(),
            stale_reason: None,
            input_sent: true,
            precondition_evidence,
            postcondition_evidence,
            recovery_hint: Some(recovery_hint.into()),
        }
    }
}

/// Result of checking a file on disk against a [`FileVerificationSpec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileCheckOutcome {
    Verified(Value),
    Pending(String),
    Mismatch(String),
}

fn window_evidence(window: &DesktopWindow) -> Value {
    json!({
        "id": window.id,
        "app": window.app,
        "title": window.title,
        "focused": window.focused,
        "bounds": {
            "x": window.x,
            "y": window.y,
            "width": window.width,
            "height": window.height,
        }
    })
}

fn element_evidence(node: &AxNode) -> Value {
    json!({
        "ref": node.ref_,
        "role": node.role,
        "title": node.title,
        "value": node.value,
        "enabled": node.enabled,
        "focused": node.focused,
        "selected":node.selected,
    })
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

/// Validates window-level preconditions (existence, bounds, focus, title, app) before any input.
fn check_window_precondition(
    session: &DesktopSession,
    action: &str,
    target: &str,
    precondition: Option<&ActionPrecondition>,
) -> Result<(DesktopWindow, Value), Box<VerifiedActionResult>> {
    let window_id = precondition
        .and_then(|p| p.window_id.as_deref())
        .unwrap_or(target);

    let window = match session.window(window_id) {
        Ok(win) => win,
        Err(err) => {
            return Err(Box::new(VerifiedActionResult::not_applied(
                action,
                StaleReason::WindowMissing,
                format!("Target window '{window_id}' is no longer available: {err}"),
                Some(json!({ "requestedWindowId": window_id })),
                "Re-list windows to check whether the window closed, changed ID, or moved.",
            )));
        }
    };
    let evidence = window_evidence(&window);

    let Some(pre) = precondition else {
        return Ok((window, evidence));
    };

    if let Some(pid) = pre.expected_pid
        && window.pid != Some(pid)
    {
        return Err(Box::new(VerifiedActionResult::not_applied(
            action,
            StaleReason::AppChanged,
            format!(
                "Cannot confirm target window '{}' still belongs to PID {pid}",
                window.id
            ),
            Some(evidence),
            "Re-resolve the focused window and confirm its owner before continuing.",
        )));
    }

    if let Some(expected_bounds) = pre.expected_bounds
        && !expected_bounds.matches(&window)
    {
        return Err(Box::new(VerifiedActionResult::not_applied(
            action,
            StaleReason::WindowMoved,
            format!(
                "Target window '{}' moved or resized (expected {}x{} at {},{}; observed {}x{} at {},{})",
                window.id,
                expected_bounds.width,
                expected_bounds.height,
                expected_bounds.x,
                expected_bounds.y,
                window.width,
                window.height,
                window.x,
                window.y
            ),
            Some(evidence),
            "Re-observe the window/dialog geometry and resolve fresh targets before retrying.",
        )));
    }

    if pre.require_focused == Some(true) && !window.focused {
        return Err(Box::new(VerifiedActionResult::not_applied(
            action,
            StaleReason::FocusChanged,
            format!(
                "Target window '{}' ({}) is not focused; refusing to send input after focus change",
                window.id, window.title
            ),
            Some(evidence),
            "Inspect which window now has focus (e.g. a modal or app switch) before continuing.",
        )));
    }

    if let Some(expected_title) = &pre.expected_title_contains
        && !contains_ignore_case(&window.title, expected_title)
    {
        return Err(Box::new(VerifiedActionResult::not_applied(
            action,
            StaleReason::TitleChanged,
            format!(
                "Target window '{}' title {:?} does not contain {:?}",
                window.id, window.title, expected_title
            ),
            Some(evidence),
            "Re-observe the window title to confirm you are still on the intended document or account.",
        )));
    }

    if let Some(expected_app) = &pre.expected_app_contains
        && !contains_ignore_case(&window.app, expected_app)
    {
        return Err(Box::new(VerifiedActionResult::not_applied(
            action,
            StaleReason::AppChanged,
            format!(
                "Target window '{}' app {:?} does not contain {:?}",
                window.id, window.app, expected_app
            ),
            Some(evidence),
            "Re-select the intended application window before retrying.",
        )));
    }

    Ok((window, evidence))
}

/// Resolves an unambiguous AX element target and validates its role, title, and enabled state.
fn resolve_element_target(
    session: &DesktopSession,
    action: &str,
    target: &str,
    element_ref: Option<&str>,
    element_query: Option<&AxQuery>,
    precondition: Option<&ActionPrecondition>,
    window_ev: &Value,
) -> Result<AxNode, Box<VerifiedActionResult>> {
    let node = if let Some(reference) = element_ref {
        match session.ax_node(reference.to_owned()) {
            Ok(node) => node,
            Err(err) => {
                return Err(Box::new(VerifiedActionResult::not_applied(
                    action,
                    StaleReason::ElementStale,
                    format!("Element ref '{reference}' is stale or missing: {err}"),
                    Some(window_ev.clone()),
                    "Re-snapshot the accessibility tree (`win.ax()` / `win.find()`) before retrying.",
                )));
            }
        }
    } else if let Some(query) = element_query {
        let matches = match session.ax_query(target.to_owned(), query.clone()) {
            Ok(nodes) => nodes,
            Err(err) => {
                return Err(Box::new(VerifiedActionResult::not_applied(
                    action,
                    StaleReason::ElementStale,
                    format!("Accessibility query failed before dispatch: {err}"),
                    Some(window_ev.clone()),
                    "Inspect the window accessibility tree to locate a valid control.",
                )));
            }
        };
        if matches.is_empty() {
            return Err(Box::new(VerifiedActionResult::not_applied(
                action,
                StaleReason::ElementStale,
                format!("No element matched query {query:?} in window '{target}'"),
                Some(window_ev.clone()),
                "Wait for the control to appear or re-observe the accessibility tree.",
            )));
        }
        if matches.len() > 1 {
            let candidates: Vec<Value> = matches.iter().map(element_evidence).collect();
            return Err(Box::new(VerifiedActionResult::not_applied(
                action,
                StaleReason::AmbiguousTarget,
                format!(
                    "Query matched {} elements in window '{target}'; refusing ambiguous action",
                    matches.len()
                ),
                Some(json!({ "window": window_ev, "candidates": candidates })),
                "Narrow the query (role/title/value) or ask the user to disambiguate.",
            )));
        }
        matches.into_iter().next().expect("checked non-empty")
    } else {
        return Err(Box::new(VerifiedActionResult::not_applied(
            action,
            StaleReason::PreconditionFailed,
            "No element_ref or element_query was provided",
            Some(window_ev.clone()),
            "Provide an element_ref or unambiguous element_query.",
        )));
    };

    let require_enabled = precondition
        .and_then(|p| p.require_element_enabled)
        .unwrap_or(true);
    if require_enabled && !node.enabled {
        return Err(Box::new(VerifiedActionResult::not_applied(
            action,
            StaleReason::ElementDisabled,
            format!(
                "Target element '{}' ({:?}) is disabled",
                node.ref_, node.title
            ),
            Some(json!({ "window": window_ev, "element": element_evidence(&node) })),
            "Wait until the control is enabled or check required prerequisite fields.",
        )));
    }

    if let Some(expected_role) = precondition.and_then(|p| p.expected_element_role.as_deref())
        && !node.role.eq_ignore_ascii_case(expected_role)
    {
        return Err(Box::new(VerifiedActionResult::not_applied(
            action,
            StaleReason::PreconditionFailed,
            format!(
                "Target element '{}' role {:?} does not match expected {:?}",
                node.ref_, node.role, expected_role
            ),
            Some(json!({ "window": window_ev, "element": element_evidence(&node) })),
            "Re-resolve the control with the expected role before retrying.",
        )));
    }

    if let Some(expected_title) = precondition.and_then(|p| p.expected_element_title.as_deref()) {
        let actual = node.title.as_deref().unwrap_or("");
        if !contains_ignore_case(actual, expected_title) {
            return Err(Box::new(VerifiedActionResult::not_applied(
                action,
                StaleReason::PreconditionFailed,
                format!(
                    "Target element '{}' title {:?} does not contain {:?}",
                    node.ref_, node.title, expected_title
                ),
                Some(json!({ "window": window_ev, "element": element_evidence(&node) })),
                "Re-observe the UI to confirm the control's label has not changed.",
            )));
        }
    }

    Ok(node)
}

/// Evaluates an [`ExpectedResult`] once against live desktop and filesystem state.
fn evaluate_expectation(
    session: &DesktopSession,
    target: &str,
    expect: &ExpectedResult,
    exact_ref: Option<&str>,
    started_at_ms: u64,
) -> Result<Option<Value>, String> {
    let mut evidence = serde_json::Map::new();

    if let Some(expected_title) = &expect.window_title_contains {
        let win = session
            .window(target)
            .map_err(|e| format!("failed to inspect window '{target}': {e}"))?;
        if !contains_ignore_case(&win.title, expected_title) {
            return Ok(None);
        }
        evidence.insert("window".into(), window_evidence(&win));
    }

    if let Some(dialog_title) = &expect.dialog_title_contains {
        let windows = session
            .list_windows()
            .map_err(|e| format!("failed to list windows: {e}"))?;
        if let Some(dialog_win) = windows
            .iter()
            .find(|w| contains_ignore_case(&w.title, dialog_title))
        {
            evidence.insert("dialogWindow".into(), window_evidence(dialog_win));
        } else {
            let ax_matches = session
                .ax_query(
                    target.to_owned(),
                    AxQuery {
                        role: None,
                        title: Some(dialog_title.clone()),
                        value: None,
                        limit: Some(5),
                    },
                )
                .unwrap_or_default();
            if let Some(node) = ax_matches.first() {
                evidence.insert("dialogElement".into(), element_evidence(node));
            } else {
                return Ok(None);
            }
        }
    }

    if let Some(query) = &expect.element_query {
        let matches = session
            .ax_query(target.to_owned(), query.clone())
            .map_err(|err| format!("postcondition query failed: {err}"))?;
        if expect.element_absent == Some(true) {
            if !matches.is_empty() {
                return Ok(None);
            }
            evidence.insert("elementAbsent".into(), json!(true));
        } else {
            let Some(node) = matches.first() else {
                return Ok(None);
            };
            if !expect.matches_node(node) {
                return Ok(None);
            }
            evidence.insert("element".into(), element_evidence(node));
        }
    } else if let Some(reference) = exact_ref {
        let node = session
            .ax_node(reference.to_owned())
            .map_err(|err| format!("postcondition ref failed: {err}"))?;
        if node.window_id.as_deref() != Some(target) || !expect.matches_node(&node) {
            return Ok(None);
        }
        evidence.insert("element".into(), element_evidence(&node));
    }

    if let Some(path) = &expect.file_path {
        let mut spec = expect.file_verify.clone().unwrap_or_default();
        if spec.must_be_newer_than_start.unwrap_or(false) && spec.must_be_newer_than_ms.is_none() {
            spec.must_be_newer_than_ms = Some(started_at_ms);
        }
        match verify_file_on_disk(Path::new(path), &spec) {
            FileCheckOutcome::Verified(file_ev) => {
                evidence.insert("file".into(), file_ev);
            }
            FileCheckOutcome::Pending(_) => return Ok(None),
            FileCheckOutcome::Mismatch(reason) => return Err(reason),
        }
    }

    Ok(Some(Value::Object(evidence)))
}

/// Polls an [`ExpectedResult`] until verified, mismatched, or timed out.
fn poll_expectation(
    session: &DesktopSession,
    target: &str,
    expect: &ExpectedResult,
    exact_ref: Option<&str>,
    started_at_ms: u64,
) -> Result<Value, String> {
    let mut wait = VerificationWait::new(expect.timeout(), expect.poll_interval_ms);
    loop {
        session.check_admission().map_err(|e| e.to_string())?;
        if let Some(evidence) =
            evaluate_expectation(session, target, expect, exact_ref, started_at_ms)?
        {
            return Ok(evidence);
        }
        wait.retry(session, || {
            format!(
                "postcondition was not observed within {}ms",
                expect.timeout().as_millis()
            )
        })?;
    }
}

/// Verifies a file on disk against format, freshness, size, and document content checks.
pub fn verify_file_on_disk(path: &Path, spec: &FileVerificationSpec) -> FileCheckOutcome {
    let metadata = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(_) => {
            return FileCheckOutcome::Pending(format!(
                "file '{}' does not exist yet",
                path.display()
            ));
        }
    };
    if !metadata.is_file() {
        return FileCheckOutcome::Mismatch(format!("'{}' is not a regular file", path.display()));
    }
    let min_bytes = spec.min_bytes.unwrap_or(1);
    let size = metadata.len();
    if size < min_bytes {
        return FileCheckOutcome::Pending(format!(
            "file '{}' is {size} bytes (minimum {min_bytes})",
            path.display()
        ));
    }
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);
    if let Some(min_ms) = spec.must_be_newer_than_ms
        && modified_ms < min_ms
    {
        return FileCheckOutcome::Pending(format!(
            "file '{}' mtime ({modified_ms}) predates threshold ({min_ms})",
            path.display()
        ));
    }

    if size > MAX_VERIFY_FILE_BYTES {
        return FileCheckOutcome::Mismatch(format!(
            "file '{}' ({size} bytes) exceeds verification read cap ({MAX_VERIFY_FILE_BYTES} bytes)",
            path.display()
        ));
    }

    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(err) => {
            return FileCheckOutcome::Pending(format!(
                "failed to read '{}': {err}",
                path.display()
            ));
        }
    };

    let mut pdf_version: Option<String> = None;
    if spec.format == FileFormat::Pdf {
        if !bytes.starts_with(PDF_HEADER) {
            return FileCheckOutcome::Mismatch(format!(
                "file '{}' does not start with %PDF- header",
                path.display()
            ));
        }
        let tail_start = bytes.len().saturating_sub(PDF_EOF_SCAN_TAIL);
        let tail = &bytes[tail_start..];
        let has_eof = tail
            .windows(PDF_EOF_MARKER.len())
            .any(|w| w == PDF_EOF_MARKER);
        if !has_eof {
            return FileCheckOutcome::Pending(format!(
                "PDF '{}' is missing trailing %%EOF marker (may still be flushing)",
                path.display()
            ));
        }
        let header_line_end = bytes
            .iter()
            .take(16)
            .position(|&b| b == b'\n' || b == b'\r')
            .unwrap_or(bytes.len().min(16));
        pdf_version = Some(String::from_utf8_lossy(&bytes[..header_line_end]).into_owned());
    }

    let mut matched_substrings = Vec::new();
    if !spec.expected_text_substrings.is_empty() {
        let lossy = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
        let mut missing = Vec::new();
        for needle in &spec.expected_text_substrings {
            if lossy.contains(&needle.to_ascii_lowercase()) {
                matched_substrings.push(needle.clone());
            } else {
                missing.push(needle.clone());
            }
        }
        if !missing.is_empty() {
            return FileCheckOutcome::Mismatch(format!(
                "file '{}' is missing expected document text: {:?}",
                path.display(),
                missing
            ));
        }
    }

    FileCheckOutcome::Verified(json!({
        "path": path.display().to_string(),
        "bytes": size,
        "modifiedMs": modified_ms,
        "format": spec.format,
        "pdfVersion": pdf_version,
        "matchedSubstrings": matched_substrings,
    }))
}

/// Executes a verified `press` action: checks preconditions, sends at most one
/// press/menu/chord action, and polls fresh postconditions.
pub fn verified_press(
    session: &DesktopSession,
    req: &VerifiedPressRequest,
) -> VerifiedActionResult {
    dispatch_press(session, req, false)
}

/// Only reachable from the explicit element activation helper. Ordinary
/// verified press and background-only sequences never opt in to pointer input.
pub(super) fn verified_activation_click(
    session: &DesktopSession,
    req: &VerifiedPressRequest,
) -> VerifiedActionResult {
    if req.element_ref.is_none()
        || req.menu_path.is_some()
        || req.key_chord.is_some()
        || req.element_query.is_some()
    {
        return VerifiedActionResult::not_applied(
            "click",
            StaleReason::PreconditionFailed,
            "Activation requires one exact ref",
            None,
            "Inspect the window's ax() tree.",
        );
    }
    dispatch_press(session, req, true)
}

fn ax_node_bounds(node: &AxNode) -> Option<Rect> {
    match (node.x, node.y, node.width, node.height) {
        (Some(x), Some(y), Some(width), Some(height)) => Some(Rect {
            x: x.round() as i32,
            y: y.round() as i32,
            width: width.max(0.0).round() as u32,
            height: height.max(0.0).round() as u32,
        }),
        _ => None,
    }
}

fn emit_verified_overlay(action: &str, label: &str, bounds: Option<Rect>, clicking: bool) {
    let cursor = bounds.map(|b| (b.x + (b.width as i32) / 2, b.y + (b.height as i32) / 2));
    emit_global_overlay(DesktopOverlayState {
        mode: OverlayMode::Acting,
        status_text: Some(format!("Dial · {action} {label}")),
        target_bounds: bounds,
        target_label: Some(label.to_owned()),
        cursor,
        clicking,
        can_interrupt: true,
        pending_risk_step_id: None,
    });
}

fn finish_verified_overlay(cancelled: bool) {
    if cancelled {
        emit_global_overlay(DesktopOverlayState {
            mode: OverlayMode::YieldedToUser,
            status_text: Some("Yielded to user".into()),
            can_interrupt: false,
            ..DesktopOverlayState::default()
        });
    } else {
        emit_global_overlay(DesktopOverlayState::default());
    }
}

/// The dispatched action a trajectory record describes.
struct DispatchedStep<'a> {
    window: &'a DesktopWindow,
    node: Option<&'a AxNode>,
    action_kind: &'a str,
    /// Length of typed text; the text itself is never recorded.
    text_len: Option<usize>,
    key_chord: Option<&'a [String]>,
    started_at_ms: u64,
}

fn record_verified_trajectory(
    session: &DesktopSession,
    step: &DispatchedStep<'_>,
    outcome: ActionOutcome,
    user_interrupted: bool,
) {
    let Some(recorder) = TrajectoryRecorder::global_from_env() else {
        return;
    };
    let &DispatchedStep {
        window,
        node,
        action_kind,
        text_len,
        key_chord,
        started_at_ms,
    } = step;
    let mut before = UiStateSnapshot::from_live(Some(window), None);
    if let Some(n) = node {
        before.ax_nodes.push(CompactAxNode::from(n));
    }
    let after_win = session.window(&window.id).ok();
    let mut after = UiStateSnapshot::from_live(after_win.as_ref().or(Some(window)), None);
    if let Some(n) = node
        && let Ok(fresh) = session.ax_node(n.ref_.clone())
    {
        after.ax_nodes.push(CompactAxNode::from(&fresh));
    }
    let label = node.and_then(|n| n.title.as_deref()).unwrap_or(action_kind);
    let role = node.map_or("button", |n| n.role.as_str());
    let risk = AxHeuristicWorldModel::classify_risk(label, role);
    let bounds = node.and_then(ax_node_bounds);
    let record = TrajectoryRecord {
        schema_version: TRAJECTORY_SCHEMA_VERSION,
        session_id: format!("desktop-{}", window.id),
        step_index: 0,
        recorded_at_ms: 0,
        latency_ms: now_epoch_ms().saturating_sub(started_at_ms),
        goal: None,
        delta: AxDelta::compute(&before, &after),
        before,
        action: RecordedAction {
            kind: action_kind.to_owned(),
            target: Some(window.id.clone()),
            element_ref: node.map(|n| n.ref_.clone()),
            point: bounds.map(|b| (b.x + (b.width as i32) / 2, b.y + (b.height as i32) / 2)),
            text_len,
            key_chord: key_chord.map(<[String]>::to_vec),
            risk,
        },
        after,
        outcome,
        user_interrupted,
        steered: false,
    };
    let _ = recorder.record_step(record, None, None);
}

fn dispatch_press(
    session: &DesktopSession,
    req: &VerifiedPressRequest,
    activation_click: bool,
) -> VerifiedActionResult {
    let session = &session.admit();
    let action = if activation_click { "click" } else { "press" };
    // Without a query, read value/focus from the exact pressed handle, not a
    // similarly named sibling. Never infer a ref for menu or keyboard actions.
    let exact_ref = req.element_ref.as_deref().filter(|_| {
        req.menu_path.is_none()
            && req.key_chord.is_none()
            && req.expect.element_query.is_none()
            && (req.expect.element_value_equals.is_some()
                || req.expect.element_focused.is_some()
                || req.expect.selected.is_some())
    });
    if !req.expect.has_any_assertion() && exact_ref.is_none() {
        return VerifiedActionResult::not_applied(
            action,
            StaleReason::PreconditionFailed,
            "Verified press requires at least one postcondition in `expect`",
            None,
            "Specify an observable `expect` condition (windowTitleContains, dialogTitleContains, elementQuery, or filePath).",
        );
    }

    let (window, window_ev) =
        match check_window_precondition(session, action, &req.target, req.precondition.as_ref()) {
            Ok(pair) => pair,
            Err(rejected) => return *rejected,
        };

    let started_at_ms = now_epoch_ms();

    // Dispatch one grounded route.
    let mut resolved_node: Option<AxNode> = None;
    let (pre_ev, dispatch_result) = if let Some(menu_path) = &req.menu_path {
        if menu_path.is_empty() {
            return VerifiedActionResult::not_applied(
                action,
                StaleReason::PreconditionFailed,
                "menuPath must not be empty",
                Some(window_ev),
                "Pass a non-empty menu path such as [\"File\", \"Export as PDF…\"].",
            );
        }
        emit_verified_overlay("Menu", &menu_path.join(" > "), None, true);
        let opts = req.takeover.map(|takeover| MenuSelectOptions {
            takeover: Some(takeover),
        });
        (
            json!({ "window": window_ev, "menuPath": menu_path }),
            session.menu_select(window.id.clone(), menu_path.clone(), opts),
        )
    } else if let Some(keys) = &req.key_chord {
        if keys.is_empty() {
            return VerifiedActionResult::not_applied(
                action,
                StaleReason::PreconditionFailed,
                "keyChord must not be empty",
                Some(window_ev),
                "Pass a non-empty key chord such as [\"cmd\", \"s\"].",
            );
        }
        emit_verified_overlay("Key", &keys.join("+"), None, false);
        let opts = req.takeover.map(|takeover| PointerOptions {
            takeover: Some(takeover),
            ..Default::default()
        });
        (
            json!({ "window": window_ev, "keyChord": keys }),
            session.key_chord(window.id.clone(), keys.clone(), opts),
        )
    } else {
        let node = match resolve_element_target(
            session,
            action,
            &window.id,
            req.element_ref.as_deref(),
            req.element_query.as_ref(),
            req.precondition.as_ref(),
            &window_ev,
        ) {
            Ok(node) => node,
            Err(rejected) => return *rejected,
        };
        let label = node.title.as_deref().unwrap_or(node.role.as_str());
        emit_verified_overlay("Press", label, ax_node_bounds(&node), true);
        let ref_id = node.ref_.clone();
        let ev = json!({ "window": window_ev, "element": element_evidence(&node) });
        resolved_node = Some(node);
        (
            ev,
            if activation_click {
                session.ax_activation_click(ref_id, window.id.clone())
            } else {
                session.ax_perform(ref_id, "press".to_owned())
            },
        )
    };

    let step = DispatchedStep {
        window: &window,
        node: resolved_node.as_ref(),
        action_kind: action,
        text_len: None,
        key_chord: req.key_chord.as_deref(),
        started_at_ms,
    };
    if let Err(err) = dispatch_result {
        let cancelled = err.code == crate::computer::desktop::error::ErrorCode::Cancelled;
        finish_verified_overlay(cancelled);
        if activation_click && err.code == crate::computer::desktop::error::ErrorCode::StaleRef {
            return VerifiedActionResult::not_applied(
                action,
                StaleReason::ElementStale,
                err.to_string(),
                Some(pre_ev),
                "Re-inspect the element and its window.",
            );
        }
        record_verified_trajectory(session, &step, ActionOutcome::Unknown, cancelled);
        return VerifiedActionResult::unknown(
            action,
            format!("{action} dispatch returned an error: {err}"),
            Some(pre_ev),
            None,
            "Inspect live window/dialog state before retrying; the action may have partially applied.",
        );
    }

    let result = match poll_expectation(session, &window.id, &req.expect, exact_ref, started_at_ms)
    {
        Ok(post_ev) => VerifiedActionResult::verified(
            action,
            format!("{action} action applied and postcondition verified"),
            true,
            Some(pre_ev),
            Some(post_ev),
        ),
        Err(reason) => VerifiedActionResult::unknown(
            action,
            format!("{action} input was sent, but postcondition could not be verified: {reason}"),
            Some(pre_ev),
            None,
            "Re-observe the target window and any new dialogs before retrying.",
        ),
    };
    finish_verified_overlay(false);
    record_verified_trajectory(session, &step, result.outcome, false);
    result
}

/// Executes a verified `fill` action: validates target, sets value, and reads back
/// live element state to confirm the field holds the expected text.
pub fn verified_fill(session: &DesktopSession, req: &VerifiedFillRequest) -> VerifiedActionResult {
    let session = &session.admit();
    let action = "fill";
    let (window, window_ev) =
        match check_window_precondition(session, action, &req.target, req.precondition.as_ref()) {
            Ok(pair) => pair,
            Err(rejected) => return *rejected,
        };

    let node = match resolve_element_target(
        session,
        action,
        &window.id,
        req.element_ref.as_deref(),
        req.element_query.as_ref(),
        req.precondition.as_ref(),
        &window_ev,
    ) {
        Ok(node) => node,
        Err(rejected) => return *rejected,
    };

    let pre_ev = json!({ "window": window_ev, "element": element_evidence(&node) });
    let started_at_ms = now_epoch_ms();
    let label = node.title.as_deref().unwrap_or(node.role.as_str());
    emit_verified_overlay("Fill", label, ax_node_bounds(&node), false);

    let dispatch_result = if req.use_keyboard == Some(true) {
        let opts = req.takeover.map(|takeover| PointerOptions {
            takeover: Some(takeover),
            ..Default::default()
        });
        session
            .ax_focus(node.ref_.clone())
            .and_then(|()| session.type_text(window.id.clone(), req.value.clone(), opts))
    } else {
        session.ax_set_value(node.ref_.clone(), req.value.clone())
    };

    let step = DispatchedStep {
        window: &window,
        node: Some(&node),
        action_kind: action,
        text_len: Some(req.value.len()),
        key_chord: None,
        started_at_ms,
    };
    if let Err(err) = dispatch_result {
        let cancelled = err.code == crate::computer::desktop::error::ErrorCode::Cancelled;
        finish_verified_overlay(cancelled);
        record_verified_trajectory(session, &step, ActionOutcome::Unknown, cancelled);
        return VerifiedActionResult::unknown(
            action,
            format!("Fill dispatch returned an error: {err}"),
            Some(pre_ev),
            None,
            "Read the field's live value before retrying to avoid duplicated text.",
        );
    }

    let result = if let Some(expect) = &req.expect
        && expect.has_any_assertion()
    {
        match poll_expectation(session, &window.id, expect, None, started_at_ms) {
            Ok(post_ev) => VerifiedActionResult::verified(
                action,
                "Fill action applied and custom postcondition verified",
                true,
                Some(pre_ev),
                Some(post_ev),
            ),
            Err(reason) => VerifiedActionResult::unknown(
                action,
                format!("Fill input was sent, but postcondition could not be verified: {reason}"),
                Some(pre_ev),
                None,
                "Read the control value before retrying.",
            ),
        }
    } else {
        // Default postcondition: read back live element value until it matches `req.value`.
        let timeout = req.expect.as_ref().map_or(
            Duration::from_millis(DEFAULT_TIMEOUT_MS),
            ExpectedResult::timeout,
        );
        let mut wait = VerificationWait::new(
            timeout,
            req.expect.as_ref().and_then(|e| e.poll_interval_ms),
        );
        loop {
            let observed = session.ax_node(node.ref_.clone()).ok();
            if let Some(fresh) = &observed
                && fresh.value.as_deref() == Some(req.value.as_str())
            {
                break VerifiedActionResult::verified(
                    action,
                    "Fill action applied and live element value matched expected text",
                    true,
                    Some(pre_ev),
                    Some(json!({ "element": element_evidence(fresh) })),
                );
            }
            if let Err(reason) = wait.retry(session, || {
                format!(
                    "Fill input was sent, but element '{}' value did not match expected text within {}ms",
                    node.ref_,
                    timeout.as_millis()
                )
            }) {
                break VerifiedActionResult::unknown(
                    action,
                    reason,
                    Some(pre_ev),
                    observed.map(|n| json!({ "element": element_evidence(&n) })),
                    "Inspect the field's current value before retrying.",
                );
            }
        }
    };
    finish_verified_overlay(false);
    record_verified_trajectory(session, &step, result.outcome, false);
    result
}

/// Executes a verified `save`/`export` workflow step:
/// 1. Optionally checks if the destination file is already verified on disk (prevents duplicates after a timeout).
/// 2. Guards against overwriting an existing file when `overwrite` is false.
/// 3. Validates source window preconditions, triggers export/save, waits for Save dialog, fills destination, confirms, and verifies the saved file on disk.
pub fn verified_save_export(
    session: &DesktopSession,
    req: &VerifiedSaveExportRequest,
) -> VerifiedActionResult {
    let session = &session.admit();
    let action = "save_export";
    let dest = Path::new(&req.destination_path);
    let overwrite = req.overwrite.unwrap_or(false);
    let check_existing_first = req.check_existing_first.unwrap_or(true);

    // Partial-success / idempotency guard: if a previous attempt timed out right before
    // the file flushed to disk, verify it now instead of triggering a duplicate export.
    if check_existing_first && dest.exists() {
        let mut existing_spec = req.verify.clone();
        existing_spec.must_be_newer_than_start = Some(false);
        if let FileCheckOutcome::Verified(file_ev) = verify_file_on_disk(dest, &existing_spec) {
            return VerifiedActionResult::verified(
                action,
                "Destination file already exists and satisfies verification; skipped duplicate export",
                false,
                Some(json!({ "destinationPath": req.destination_path })),
                Some(json!({ "file": file_ev, "reusedExisting": true })),
            );
        }
        if !overwrite {
            return VerifiedActionResult::not_applied(
                action,
                StaleReason::DestinationConflict,
                format!(
                    "Destination '{}' already exists and overwrite is false",
                    dest.display()
                ),
                Some(json!({ "destinationPath": req.destination_path })),
                "Confirm with the user whether to overwrite or choose a different filename.",
            );
        }
    }

    let (window, window_ev) =
        match check_window_precondition(session, action, &req.target, req.precondition.as_ref()) {
            Ok(pair) => pair,
            Err(rejected) => return *rejected,
        };

    let started_at_ms = now_epoch_ms();
    let timeout = Duration::from_millis(
        req.timeout_ms
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS),
    );

    // Step A: Trigger export/save if a trigger was specified.
    let mut input_sent = false;
    if let Some(menu_path) = &req.trigger_menu_path {
        let opts = req.takeover.map(|takeover| MenuSelectOptions {
            takeover: Some(takeover),
        });
        if let Err(err) = session.menu_select(window.id.clone(), menu_path.clone(), opts) {
            return VerifiedActionResult::unknown(
                action,
                format!("Failed to trigger export menu {menu_path:?}: {err}"),
                Some(window_ev),
                None,
                "Inspect whether the export dialog opened or the file appeared before retrying.",
            );
        }
        input_sent = true;
    } else if req.trigger_button_ref.is_some() || req.trigger_button_query.is_some() {
        let node = match resolve_element_target(
            session,
            action,
            &window.id,
            req.trigger_button_ref.as_deref(),
            req.trigger_button_query.as_ref(),
            req.precondition.as_ref(),
            &window_ev,
        ) {
            Ok(node) => node,
            Err(rejected) => return *rejected,
        };
        if let Err(err) = session.ax_perform(node.ref_, "press".to_owned()) {
            return VerifiedActionResult::unknown(
                action,
                format!("Failed to press export trigger button: {err}"),
                Some(window_ev),
                None,
                "Check whether the export dialog opened before retrying.",
            );
        }
        input_sent = true;
    } else if let Some(keys) = &req.trigger_key_chord {
        let opts = req.takeover.map(|takeover| PointerOptions {
            takeover: Some(takeover),
            ..Default::default()
        });
        if let Err(err) = session.key_chord(window.id.clone(), keys.clone(), opts) {
            return VerifiedActionResult::unknown(
                action,
                format!("Failed to send export shortcut {keys:?}: {err}"),
                Some(window_ev),
                None,
                "Check whether the export dialog opened before retrying.",
            );
        }
        input_sent = true;
    }

    // Step B: If dialog queries are provided, wait for the dialog, fill destination, and confirm.
    let dialog_target = if let Some(filter) = &req.dialog_window_filter {
        let mut wait = VerificationWait::new(timeout, req.poll_interval_ms);
        let found = loop {
            if let Ok(windows) = session.list_windows()
                && let Some(win) = windows.into_iter().find(|w| {
                    let app_ok = filter
                        .app
                        .as_deref()
                        .is_none_or(|a| contains_ignore_case(&w.app, a));
                    let title_ok = filter
                        .title_contains
                        .as_deref()
                        .is_none_or(|t| contains_ignore_case(&w.title, t));
                    app_ok && title_ok
                })
            {
                break Ok(win.id);
            }
            if let Err(err) = wait.retry(session, || {
                "Save/Export dialog did not appear within timeout".to_owned()
            }) {
                break Err(err);
            }
        };
        match found {
            Ok(id) => id,
            Err(reason) if input_sent => {
                return VerifiedActionResult::unknown(
                    action,
                    format!("Export trigger was sent, but {reason}"),
                    Some(window_ev),
                    None,
                    "Check open windows and disk destination before retrying.",
                );
            }
            Err(reason) => {
                return VerifiedActionResult::not_applied(
                    action,
                    StaleReason::WindowMissing,
                    reason,
                    Some(window_ev),
                    "Open the Save/Export dialog first and re-observe.",
                );
            }
        }
    } else {
        window.id.clone()
    };

    if let Some(filename_query) = &req.dialog_filename_query {
        let fill_res = verified_fill(
            session,
            &VerifiedFillRequest {
                target: dialog_target.clone(),
                element_ref: None,
                element_query: Some(filename_query.clone()),
                value: req.destination_path.clone(),
                use_keyboard: Some(false),
                takeover: req.takeover,
                precondition: None,
                expect: Some(ExpectedResult {
                    timeout_ms: Some(timeout.as_millis() as u64),
                    poll_interval_ms: req.poll_interval_ms,
                    ..Default::default()
                }),
            },
        );
        if fill_res.outcome != ActionOutcome::Verified {
            return VerifiedActionResult {
                action: action.to_owned(),
                input_sent: input_sent || fill_res.input_sent,
                outcome: if input_sent || fill_res.input_sent {
                    ActionOutcome::Unknown
                } else {
                    ActionOutcome::NotApplied
                },
                ..fill_res
            };
        }
        input_sent = true;
    }

    if let Some(confirm_query) = &req.dialog_confirm_query {
        let confirm_node = match resolve_element_target(
            session,
            action,
            &dialog_target,
            None,
            Some(confirm_query),
            None,
            &window_ev,
        ) {
            Ok(node) => node,
            Err(mut rejected) => {
                if input_sent {
                    rejected.outcome = ActionOutcome::Unknown;
                    rejected.input_sent = true;
                }
                return *rejected;
            }
        };
        if let Err(err) = session.ax_perform(confirm_node.ref_, "press".to_owned()) {
            return VerifiedActionResult::unknown(
                action,
                format!("Failed to confirm Save/Export dialog: {err}"),
                Some(window_ev),
                None,
                "Check whether the file was written before retrying.",
            );
        }
        input_sent = true;
    }

    // Step C: Verify the saved file on disk (format, freshness, size, and document identity).
    let mut file_spec = req.verify.clone();
    if file_spec.must_be_newer_than_start.unwrap_or(true)
        && file_spec.must_be_newer_than_ms.is_none()
    {
        // Allow 1-second filesystem mtime granularity slack.
        file_spec.must_be_newer_than_ms = Some(started_at_ms.saturating_sub(1_000));
    }

    let mut wait = VerificationWait::new(timeout, req.poll_interval_ms);
    loop {
        match verify_file_on_disk(dest, &file_spec) {
            FileCheckOutcome::Verified(file_ev) => {
                return VerifiedActionResult::verified(
                    action,
                    format!("Exported and verified file '{}'", dest.display()),
                    input_sent,
                    Some(window_ev),
                    Some(json!({ "file": file_ev })),
                );
            }
            FileCheckOutcome::Mismatch(reason) => {
                return VerifiedActionResult::unknown(
                    action,
                    format!("Exported file failed verification: {reason}"),
                    Some(window_ev),
                    Some(json!({ "destinationPath": req.destination_path, "mismatch": reason })),
                    "Inspect the exported file; it may be the wrong document or corrupt.",
                );
            }
            FileCheckOutcome::Pending(reason) => {
                if let Err(err) = wait.retry(session, || format!(
                    "Export input was sent, but destination file was not verified within {}ms: {reason}",
                    timeout.as_millis()
                )) {
                    return VerifiedActionResult::unknown(
                        action,
                        err,
                        Some(window_ev),
                        Some(json!({ "destinationPath": req.destination_path })),
                        "Check whether the export finished late on disk before retrying to avoid duplicates.",
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
