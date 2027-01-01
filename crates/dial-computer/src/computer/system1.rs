//! System 1 local UI loop and pluggable [`UiWorldModel`] interface.
//!
//! System 1 runs fast local micro-steps (20–80ms cadence) over live screen/AX
//! observations, predicts next-state transitions and irreversibility risk before
//! acting, reacts immediately to mid-flight [`SteeringChannel`] directives,
//! emits [`DesktopOverlayState`] updates for the desktop HUD, and optionally
//! records `(before, action, after, delta, outcome)` steps into a
//! [`TrajectoryRecorder`] for training a custom NCM UI world model.

use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::computer::desktop::DesktopSession;
use crate::computer::desktop::error::{CoreResult, DesktopError, ErrorCode};
use crate::computer::desktop::types::{AxSnapshotOptions, PointerOptions};
use crate::computer::steering::{
    ActiveSteeringGuard, SteeringChannel, SteeringDirective, SteeringSource,
};
use crate::computer::trajectory::{
    AxDelta, CompactAxNode, RecordedAction, Rect, RiskClass, TrajectoryRecord, TrajectoryRecorder,
    UiStateSnapshot,
};
use crate::computer::verified::ActionOutcome;

const DEFAULT_MAX_STEPS: usize = 24;
const DEFAULT_STEP_INTERVAL: Duration = Duration::from_millis(30);
const DEFAULT_RISK_WAIT: Duration = Duration::from_millis(50);

/// High-level goal handed from System 2 (main LLM) or updated mid-flight via steering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct System1Goal {
    pub session_id: String,
    pub instruction: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_window_id: Option<String>,
    #[serde(default)]
    pub steering_history: Vec<String>,
}

/// Raw observation fed into [`UiWorldModel::observe`].
#[derive(Debug, Clone, Default)]
pub struct UiObservation {
    pub snapshot: UiStateSnapshot,
    pub frame_png: Option<Vec<u8>>,
}

/// Coarse-to-fine UI graph produced by a [`UiWorldModel`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiGraph {
    pub snapshot: UiStateSnapshot,
    pub has_modal_or_alert: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused_ref: Option<String>,
    pub interactive_count: usize,
}

/// Action proposed by System 1 for the next micro-step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposedAction {
    pub kind: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_window_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<(i32, i32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_chord: Option<Vec<String>>,
    /// Confidence in `[0, 100]`.
    pub confidence: u8,
}

impl ProposedAction {
    pub fn to_recorded(&self, risk: RiskClass) -> RecordedAction {
        RecordedAction {
            kind: self.kind.clone(),
            target: self.target_window_id.clone(),
            element_ref: self.element_ref.clone(),
            point: self.point,
            text_len: self.text.as_ref().map(String::len),
            key_chord: self.key_chord.clone(),
            risk,
        }
    }
}

/// World-model prediction of what an action will do before executing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PredictedTransition {
    pub summary: String,
    pub risk: RiskClass,
    pub expects_window_change: bool,
    pub expects_ax_change: bool,
}

/// Fast coarse post-action verification result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TransitionCheck {
    Matched,
    Loading,
    Blocked { reason: String },
    Unexpected { reason: String },
}

/// Decision returned by [`UiWorldModel::propose_step`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepProposal {
    Act {
        action: ProposedAction,
        predicted: PredictedTransition,
    },
    Complete {
        summary: String,
    },
    EscalateToSystem2 {
        reason: String,
        uncertainty: u8,
    },
}

/// Summary of one executed System 1 micro-step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepTrace {
    pub step_id: u64,
    pub action: ProposedAction,
    pub predicted: PredictedTransition,
    pub outcome: ActionOutcome,
    pub check: TransitionCheck,
    pub latency_ms: u64,
    pub steered: bool,
}

/// Live overlay presentation state emitted to the desktop HUD.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayMode {
    #[default]
    Hidden,
    Watching,
    Acting,
    PausedForRisk,
    TutorPointing,
    YieldedToUser,
}

/// Structured overlay payload shared between System 1 and the desktop HUD window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopOverlayState {
    pub mode: OverlayMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bounds: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<(i32, i32)>,
    pub clicking: bool,
    pub can_interrupt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_risk_step_id: Option<u64>,
}

/// Sink notified whenever the System 1 loop updates on-screen HUD state.
pub trait OverlaySink: Send + Sync {
    fn update(&self, state: DesktopOverlayState);
}

static GLOBAL_OVERLAY_SINK: Mutex<Option<Arc<dyn OverlaySink>>> = Mutex::new(None);

/// Register a process-wide overlay sink (used by `dial rpc` to forward live
/// desktop overlay updates to the Tauri overlay HUD).
pub fn set_global_overlay_sink(sink: Option<Arc<dyn OverlaySink>>) {
    *GLOBAL_OVERLAY_SINK.lock() = sink;
}

/// Emit a live overlay state to the registered global sink, if any.
pub fn emit_global_overlay(state: DesktopOverlayState) {
    let sink = GLOBAL_OVERLAY_SINK.lock().clone();
    if let Some(sink) = sink {
        sink.update(state);
    }
}

/// Live [`System1Executor`] backed by a [`DesktopSession`].
pub struct DesktopSessionExecutor {
    session: Arc<DesktopSession>,
}

impl DesktopSessionExecutor {
    pub fn new(session: Arc<DesktopSession>) -> Self {
        Self { session }
    }
}

impl System1Executor for DesktopSessionExecutor {
    fn capture_observation(&self, target_window_id: Option<&str>) -> CoreResult<UiObservation> {
        let window = match target_window_id {
            Some(id) => Some(self.session.window(id)?),
            None => self.session.list_windows()?.into_iter().find(|w| w.focused),
        };
        let ax = match &window {
            Some(win) => self
                .session
                .ax_snapshot(
                    win.id.clone(),
                    Some(AxSnapshotOptions {
                        format: Some("json".into()),
                        max_depth: Some(6),
                        max_nodes: Some(250),
                        all: Some(false),
                        annotate: None,
                    }),
                )
                .ok(),
            None => None,
        };
        Ok(UiObservation {
            snapshot: UiStateSnapshot::from_live(window.as_ref(), ax.as_ref()),
            frame_png: None,
        })
    }

    fn execute_action(&self, action: &ProposedAction) -> CoreResult<ActionOutcome> {
        match action.kind.as_str() {
            "press" => {
                if let Some(ref_id) = &action.element_ref {
                    self.session.ax_perform(ref_id.clone(), "press".into())?;
                    Ok(ActionOutcome::Verified)
                } else if let (Some(target), Some((x, y))) =
                    (&action.target_window_id, action.point)
                {
                    self.session.click(
                        target.clone(),
                        f64::from(x),
                        f64::from(y),
                        Some(PointerOptions::default()),
                    )?;
                    Ok(ActionOutcome::Verified)
                } else {
                    Err(DesktopError::invalid_target(
                        "press action requires element_ref or target_window_id + point",
                    ))
                }
            }
            "click" => {
                let target = action
                    .target_window_id
                    .clone()
                    .unwrap_or_else(|| "desktop".into());
                let (x, y) = action.point.ok_or_else(|| {
                    DesktopError::invalid_target("click action requires point coordinates")
                })?;
                self.session.click(
                    target,
                    f64::from(x),
                    f64::from(y),
                    Some(PointerOptions::default()),
                )?;
                Ok(ActionOutcome::Verified)
            }
            "fill" => {
                let text = action.text.clone().unwrap_or_default();
                if let Some(ref_id) = &action.element_ref {
                    self.session.ax_set_value(ref_id.clone(), text)?;
                    Ok(ActionOutcome::Verified)
                } else {
                    let target = action
                        .target_window_id
                        .clone()
                        .unwrap_or_else(|| "desktop".into());
                    self.session.type_text(target, text, None)?;
                    Ok(ActionOutcome::Verified)
                }
            }
            "key_chord" => {
                let target = action
                    .target_window_id
                    .clone()
                    .unwrap_or_else(|| "desktop".into());
                let keys = action.key_chord.clone().unwrap_or_default();
                self.session.key_chord(target, keys, None)?;
                Ok(ActionOutcome::Verified)
            }
            other => Err(DesktopError::invalid_target(format!(
                "unsupported System 1 action kind '{other}'"
            ))),
        }
    }
}

/// Pluggable UI World Model interface.
///
/// Today [`AxHeuristicWorldModel`] implements this over live AX snapshots;
/// a custom local NCM UI World Model plugs in by implementing this exact trait.
pub trait UiWorldModel: Send + Sync {
    fn name(&self) -> &'static str;

    fn observe(&self, observation: &UiObservation) -> CoreResult<UiGraph>;

    fn propose_step(
        &self,
        goal: &System1Goal,
        graph: &UiGraph,
        history: &[StepTrace],
    ) -> CoreResult<StepProposal>;

    fn predict_transition(
        &self,
        graph: &UiGraph,
        action: &ProposedAction,
    ) -> CoreResult<PredictedTransition>;

    fn verify_transition(
        &self,
        before: &UiGraph,
        after: &UiGraph,
        predicted: &PredictedTransition,
    ) -> TransitionCheck;
}

/// Execution backend abstracted from [`System1Runner`] so the loop works against
/// live desktop sessions and deterministic test environments alike.
pub trait System1Executor: Send + Sync {
    fn capture_observation(&self, target_window_id: Option<&str>) -> CoreResult<UiObservation>;
    fn execute_action(&self, action: &ProposedAction) -> CoreResult<ActionOutcome>;
}

/// Configuration for [`System1Runner`].
#[derive(Debug, Clone)]
pub struct System1Config {
    pub max_steps: usize,
    pub step_interval: Duration,
    pub risk_approval_timeout: Duration,
    pub auto_approve_consequential: bool,
    pub min_confidence: u8,
}

impl Default for System1Config {
    fn default() -> Self {
        Self {
            max_steps: DEFAULT_MAX_STEPS,
            step_interval: DEFAULT_STEP_INTERVAL,
            risk_approval_timeout: Duration::from_secs(0),
            auto_approve_consequential: false,
            min_confidence: 55,
        }
    }
}

/// Terminal outcome of a System 1 local run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum System1Outcome {
    Completed {
        summary: String,
        steps: Vec<StepTrace>,
    },
    EscalatedToSystem2 {
        reason: String,
        uncertainty: u8,
        steps: Vec<StepTrace>,
    },
    PausedForRisk {
        step_id: u64,
        action: ProposedAction,
        predicted: PredictedTransition,
        steps: Vec<StepTrace>,
    },
    UserInterrupted {
        reason: String,
        steps: Vec<StepTrace>,
    },
    Stopped {
        reason: Option<String>,
        steps: Vec<StepTrace>,
    },
    StepBudgetExhausted {
        steps: Vec<StepTrace>,
    },
}

/// Fast local System 1 runner coordinating observation, steering, risk gating,
/// execution, overlay updates, and optional trajectory recording.
pub struct System1Runner<M, E> {
    model: M,
    executor: E,
    config: System1Config,
    steering: SteeringChannel,
    recorder: Option<Arc<TrajectoryRecorder>>,
    overlay: Option<Arc<dyn OverlaySink>>,
}

impl<M: UiWorldModel, E: System1Executor> System1Runner<M, E> {
    pub fn new(model: M, executor: E) -> Self {
        Self {
            model,
            executor,
            config: System1Config::default(),
            steering: SteeringChannel::new(),
            recorder: None,
            overlay: None,
        }
    }

    pub fn with_config(mut self, config: System1Config) -> Self {
        self.config = config;
        self
    }

    pub fn with_steering(mut self, steering: SteeringChannel) -> Self {
        self.steering = steering;
        self
    }

    pub fn with_recorder(mut self, recorder: Arc<TrajectoryRecorder>) -> Self {
        self.recorder = Some(recorder);
        self
    }

    pub fn with_overlay(mut self, overlay: Arc<dyn OverlaySink>) -> Self {
        self.overlay = Some(overlay);
        self
    }

    pub fn steering(&self) -> &SteeringChannel {
        &self.steering
    }

    pub fn run(&self, mut goal: System1Goal) -> CoreResult<System1Outcome> {
        let _active_steering = ActiveSteeringGuard::register(self.steering.clone());
        let mut steps: Vec<StepTrace> = Vec::new();
        let mut paused = false;

        self.emit_overlay(DesktopOverlayState {
            mode: OverlayMode::Watching,
            status_text: Some(format!(
                "Dial ({}) · {}",
                self.model.name(),
                goal.instruction
            )),
            can_interrupt: true,
            ..DesktopOverlayState::default()
        });

        for step_idx in 0..self.config.max_steps {
            let step_id = (step_idx + 1) as u64;
            let mut steered_this_step = false;

            // 1. Drain any mid-flight steering directives before proposing.
            match self.apply_steering(&mut goal, &mut paused, &mut steered_this_step, None) {
                SteeringFlow::Continue => {}
                SteeringFlow::Stop(reason) => {
                    self.emit_overlay(DesktopOverlayState::default());
                    return Ok(System1Outcome::Stopped { reason, steps });
                }
                SteeringFlow::RiskDecision(_) => {}
            }

            while paused {
                let directives = self.steering.wait_for_directives(DEFAULT_RISK_WAIT);
                for directive in directives {
                    if let SteeringFlow::Stop(reason) = self.handle_directive(
                        directive,
                        &mut goal,
                        &mut paused,
                        &mut steered_this_step,
                        None,
                    ) {
                        self.emit_overlay(DesktopOverlayState::default());
                        return Ok(System1Outcome::Stopped { reason, steps });
                    }
                }
            }

            // 2. Observe current screen + AX state.
            let before_obs = self
                .executor
                .capture_observation(goal.target_window_id.as_deref())?;
            let before_graph = self.model.observe(&before_obs)?;

            // 3. Propose next micro-step.
            let proposal = self.model.propose_step(&goal, &before_graph, &steps)?;
            let (action, predicted) = match proposal {
                StepProposal::Complete { summary } => {
                    self.emit_overlay(DesktopOverlayState::default());
                    return Ok(System1Outcome::Completed { summary, steps });
                }
                StepProposal::EscalateToSystem2 {
                    reason,
                    uncertainty,
                } => {
                    self.emit_overlay(DesktopOverlayState::default());
                    return Ok(System1Outcome::EscalatedToSystem2 {
                        reason,
                        uncertainty,
                        steps,
                    });
                }
                StepProposal::Act { action, predicted } => (action, predicted),
            };

            if action.confidence < self.config.min_confidence {
                self.emit_overlay(DesktopOverlayState::default());
                return Ok(System1Outcome::EscalatedToSystem2 {
                    reason: format!(
                        "Low System 1 confidence ({}%) for '{}'",
                        action.confidence, action.label
                    ),
                    uncertainty: 100u8.saturating_sub(action.confidence),
                    steps,
                });
            }

            // 4. Risk gate for consequential/destructive actions before touching the OS.
            let needs_risk_gate = matches!(
                predicted.risk,
                RiskClass::Consequential | RiskClass::Destructive
            ) && !self.config.auto_approve_consequential;

            if needs_risk_gate {
                self.emit_overlay(DesktopOverlayState {
                    mode: OverlayMode::PausedForRisk,
                    status_text: Some(format!("Confirm: {}", predicted.summary)),
                    target_bounds: action.bounds,
                    target_label: Some(action.label.clone()),
                    cursor: action.point,
                    clicking: false,
                    can_interrupt: true,
                    pending_risk_step_id: Some(step_id),
                });

                let approved = self.wait_for_risk_approval(
                    step_id,
                    &mut goal,
                    &mut paused,
                    &mut steered_this_step,
                );
                match approved {
                    RiskGate::Approved => {}
                    RiskGate::Denied(reason) => {
                        self.emit_overlay(DesktopOverlayState::default());
                        return Ok(System1Outcome::Stopped { reason, steps });
                    }
                    RiskGate::TimedOut => {
                        return Ok(System1Outcome::PausedForRisk {
                            step_id,
                            action,
                            predicted,
                            steps,
                        });
                    }
                }
            }

            // 5. Highlight target & execute action.
            self.emit_overlay(DesktopOverlayState {
                mode: OverlayMode::Acting,
                status_text: Some(format!("Dial · {}", action.label)),
                target_bounds: action.bounds,
                target_label: Some(action.label.clone()),
                cursor: action.point,
                clicking: action.kind == "press" || action.kind == "click",
                can_interrupt: true,
                pending_risk_step_id: None,
            });

            let started = Instant::now();
            let outcome = match self.executor.execute_action(&action) {
                Ok(outcome) => outcome,
                Err(error) if error.code == ErrorCode::Cancelled => {
                    self.emit_overlay(DesktopOverlayState {
                        mode: OverlayMode::YieldedToUser,
                        status_text: Some("Yielded to user".into()),
                        can_interrupt: false,
                        ..DesktopOverlayState::default()
                    });
                    self.record_step(
                        &goal,
                        &before_obs,
                        &before_obs,
                        &action,
                        predicted.risk,
                        ActionOutcome::Unknown,
                        started.elapsed(),
                        true,
                        steered_this_step,
                    );
                    return Ok(System1Outcome::UserInterrupted {
                        reason: error.message,
                        steps,
                    });
                }
                Err(error) => return Err(error),
            };
            let elapsed = started.elapsed();

            // 6. Observe post-action state & run fast coarse verification.
            let after_obs = self
                .executor
                .capture_observation(goal.target_window_id.as_deref())?;
            let after_graph = self.model.observe(&after_obs)?;
            let check = self
                .model
                .verify_transition(&before_graph, &after_graph, &predicted);

            self.record_step(
                &goal,
                &before_obs,
                &after_obs,
                &action,
                predicted.risk,
                outcome,
                elapsed,
                false,
                steered_this_step,
            );

            steps.push(StepTrace {
                step_id,
                action,
                predicted,
                outcome,
                check: check.clone(),
                latency_ms: elapsed.as_millis() as u64,
                steered: steered_this_step,
            });

            if let TransitionCheck::Blocked { reason } = check {
                self.emit_overlay(DesktopOverlayState::default());
                return Ok(System1Outcome::EscalatedToSystem2 {
                    reason,
                    uncertainty: 80,
                    steps,
                });
            }

            if !self.config.step_interval.is_zero() && !self.steering.has_pending() {
                let _ = self.steering.wait_for_directives(self.config.step_interval);
            }
        }

        self.emit_overlay(DesktopOverlayState::default());
        Ok(System1Outcome::StepBudgetExhausted { steps })
    }

    fn wait_for_risk_approval(
        &self,
        step_id: u64,
        goal: &mut System1Goal,
        paused: &mut bool,
        steered: &mut bool,
    ) -> RiskGate {
        if self.config.risk_approval_timeout.is_zero() {
            if let SteeringFlow::RiskDecision(approved) =
                self.apply_steering(goal, paused, steered, Some(step_id))
            {
                return if approved {
                    RiskGate::Approved
                } else {
                    RiskGate::Denied(Some("Risky action denied".into()))
                };
            }
            return RiskGate::TimedOut;
        }
        let deadline = Instant::now() + self.config.risk_approval_timeout;
        loop {
            match self.apply_steering(goal, paused, steered, Some(step_id)) {
                SteeringFlow::RiskDecision(true) => return RiskGate::Approved,
                SteeringFlow::RiskDecision(false) => {
                    return RiskGate::Denied(Some("Risky action denied".into()));
                }
                SteeringFlow::Stop(reason) => return RiskGate::Denied(reason),
                SteeringFlow::Continue => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return RiskGate::TimedOut;
            }
            let directives = self
                .steering
                .wait_for_directives(remaining.min(DEFAULT_RISK_WAIT));
            for directive in directives {
                match self.handle_directive(directive, goal, paused, steered, Some(step_id)) {
                    SteeringFlow::RiskDecision(true) => return RiskGate::Approved,
                    SteeringFlow::RiskDecision(false) => {
                        return RiskGate::Denied(Some("Risky action denied".into()));
                    }
                    SteeringFlow::Stop(reason) => return RiskGate::Denied(reason),
                    SteeringFlow::Continue => {}
                }
            }
        }
    }

    fn apply_steering(
        &self,
        goal: &mut System1Goal,
        paused: &mut bool,
        steered: &mut bool,
        pending_risk_step: Option<u64>,
    ) -> SteeringFlow {
        for directive in self.steering.drain() {
            let flow = self.handle_directive(directive, goal, paused, steered, pending_risk_step);
            if !matches!(flow, SteeringFlow::Continue) {
                return flow;
            }
        }
        SteeringFlow::Continue
    }

    fn handle_directive(
        &self,
        directive: SteeringDirective,
        goal: &mut System1Goal,
        paused: &mut bool,
        steered: &mut bool,
        pending_risk_step: Option<u64>,
    ) -> SteeringFlow {
        match directive {
            SteeringDirective::Redirect {
                instruction,
                source,
            } => {
                let tag = match source {
                    SteeringSource::Voice => "voice",
                    SteeringSource::Text => "text",
                    SteeringSource::Overlay => "overlay",
                    SteeringSource::System => "system",
                };
                goal.steering_history.push(format!("[{tag}] {instruction}"));
                goal.instruction = instruction;
                *steered = true;
                SteeringFlow::Continue
            }
            SteeringDirective::Pause { reason } => {
                *paused = true;
                self.emit_overlay(DesktopOverlayState {
                    mode: OverlayMode::Watching,
                    status_text: Some(
                        reason.unwrap_or_else(|| "Paused · waiting to resume".into()),
                    ),
                    can_interrupt: true,
                    ..DesktopOverlayState::default()
                });
                SteeringFlow::Continue
            }
            SteeringDirective::Resume => {
                *paused = false;
                SteeringFlow::Continue
            }
            SteeringDirective::ApproveRisk { step_id } if pending_risk_step == Some(step_id) => {
                SteeringFlow::RiskDecision(true)
            }
            SteeringDirective::DenyRisk { step_id, .. } if pending_risk_step == Some(step_id) => {
                SteeringFlow::RiskDecision(false)
            }
            SteeringDirective::ApproveRisk { .. } | SteeringDirective::DenyRisk { .. } => {
                SteeringFlow::Continue
            }
            SteeringDirective::Stop { reason } => SteeringFlow::Stop(reason),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_step(
        &self,
        goal: &System1Goal,
        before: &UiObservation,
        after: &UiObservation,
        action: &ProposedAction,
        risk: RiskClass,
        outcome: ActionOutcome,
        elapsed: Duration,
        user_interrupted: bool,
        steered: bool,
    ) {
        let Some(recorder) = &self.recorder else {
            return;
        };
        let record = TrajectoryRecord {
            schema_version: crate::computer::trajectory::TRAJECTORY_SCHEMA_VERSION,
            session_id: goal.session_id.clone(),
            step_index: 0,
            recorded_at_ms: 0,
            latency_ms: elapsed.as_millis() as u64,
            goal: Some(goal.instruction.clone()),
            before: before.snapshot.clone(),
            action: action.to_recorded(risk),
            after: after.snapshot.clone(),
            delta: AxDelta::compute(&before.snapshot, &after.snapshot),
            outcome,
            user_interrupted,
            steered,
        };
        let _ = recorder.record_step(
            record,
            before.frame_png.as_deref(),
            after.frame_png.as_deref(),
        );
    }

    fn emit_overlay(&self, state: DesktopOverlayState) {
        if let Some(overlay) = &self.overlay {
            overlay.update(state.clone());
        }
        emit_global_overlay(state);
    }
}

enum SteeringFlow {
    Continue,
    Stop(Option<String>),
    RiskDecision(bool),
}

enum RiskGate {
    Approved,
    Denied(Option<String>),
    TimedOut,
}

/// Baseline local [`UiWorldModel`] over live AX snapshots.
///
/// Provides instant (<5ms) structured UI parsing, risk classification, and
/// simple target matching until a trained NCM UI World Model is plugged in.
#[derive(Debug, Default, Clone)]
pub struct AxHeuristicWorldModel;

impl AxHeuristicWorldModel {
    pub fn classify_risk(label: &str, role: &str) -> RiskClass {
        let lower = label.to_ascii_lowercase();
        let destructive = [
            "delete",
            "erase",
            "format",
            "destroy",
            "remove permanently",
            "empty trash",
            "wipe",
        ];
        if destructive.iter().any(|kw| lower.contains(kw)) {
            return RiskClass::Destructive;
        }
        let consequential = [
            "send",
            "submit",
            "purchase",
            "pay",
            "buy now",
            "checkout",
            "publish",
            "transfer",
            "quit",
            "shut down",
        ];
        if consequential.iter().any(|kw| lower.contains(kw)) {
            return RiskClass::Consequential;
        }
        let lower_role = role.to_ascii_lowercase();
        if lower_role.contains("button")
            || lower_role.contains("menuitem")
            || lower_role.contains("textfield")
            || lower_role.contains("checkbox")
        {
            RiskClass::Reversible
        } else {
            RiskClass::Safe
        }
    }

    fn is_interactive(node: &CompactAxNode) -> bool {
        if !node.enabled {
            return false;
        }
        let role = node.role.to_ascii_lowercase();
        role.contains("button")
            || role.contains("menuitem")
            || role.contains("textfield")
            || role.contains("textarea")
            || role.contains("checkbox")
            || role.contains("radio")
            || role.contains("link")
            || role.contains("tab")
    }

    fn center(bounds: Option<Rect>) -> Option<(i32, i32)> {
        bounds.map(|b| (b.x + (b.width as i32) / 2, b.y + (b.height as i32) / 2))
    }
}

impl UiWorldModel for AxHeuristicWorldModel {
    fn name(&self) -> &'static str {
        "ax-heuristic"
    }

    fn observe(&self, observation: &UiObservation) -> CoreResult<UiGraph> {
        let mut has_modal_or_alert = false;
        let mut focused_ref = None;
        let mut interactive_count = 0;
        for node in &observation.snapshot.ax_nodes {
            let role = node.role.to_ascii_lowercase();
            if role.contains("sheet") || role.contains("dialog") || role.contains("alert") {
                has_modal_or_alert = true;
            }
            if node.focused {
                focused_ref = Some(node.ref_id.clone());
            }
            if Self::is_interactive(node) {
                interactive_count += 1;
            }
        }
        Ok(UiGraph {
            snapshot: observation.snapshot.clone(),
            has_modal_or_alert,
            focused_ref,
            interactive_count,
        })
    }

    fn propose_step(
        &self,
        goal: &System1Goal,
        graph: &UiGraph,
        history: &[StepTrace],
    ) -> CoreResult<StepProposal> {
        let instruction_lower = goal.instruction.to_ascii_lowercase();
        let best = graph
            .snapshot
            .ax_nodes
            .iter()
            .filter(|node| Self::is_interactive(node))
            .filter_map(|node| {
                let title = node.title.as_deref()?.trim();
                if title.is_empty() {
                    return None;
                }
                let title_lower = title.to_ascii_lowercase();
                if instruction_lower.contains(&title_lower) {
                    // Prefer longer, more specific label matches; avoid repeating the exact same ref twice.
                    let repeated = history.last().and_then(|s| s.action.element_ref.as_deref())
                        == Some(node.ref_id.as_str());
                    let score = (title_lower.len() as u8).saturating_mul(10).min(95);
                    Some((if repeated { score / 2 } else { score }, node, title))
                } else {
                    None
                }
            })
            .max_by_key(|(score, _, _)| *score);

        let Some((confidence, node, title)) = best else {
            return Ok(StepProposal::EscalateToSystem2 {
                reason: format!(
                    "No matching interactive AX control for goal '{}'",
                    goal.instruction
                ),
                uncertainty: 90,
            });
        };

        let action = ProposedAction {
            kind: "press".into(),
            label: format!("Press {title}"),
            target_window_id: goal
                .target_window_id
                .clone()
                .or_else(|| graph.snapshot.window_id.clone()),
            element_ref: Some(node.ref_id.clone()),
            bounds: node.bounds,
            point: Self::center(node.bounds),
            text: None,
            key_chord: None,
            confidence,
        };
        let predicted = self.predict_transition(graph, &action)?;
        Ok(StepProposal::Act { action, predicted })
    }

    fn predict_transition(
        &self,
        _graph: &UiGraph,
        action: &ProposedAction,
    ) -> CoreResult<PredictedTransition> {
        let risk = Self::classify_risk(&action.label, "button");
        Ok(PredictedTransition {
            summary: action.label.clone(),
            risk,
            expects_window_change: false,
            expects_ax_change: true,
        })
    }

    fn verify_transition(
        &self,
        before: &UiGraph,
        after: &UiGraph,
        predicted: &PredictedTransition,
    ) -> TransitionCheck {
        let delta = AxDelta::compute(&before.snapshot, &after.snapshot);
        if after.has_modal_or_alert && !before.has_modal_or_alert {
            return TransitionCheck::Blocked {
                reason: "An unexpected modal or alert appeared after the action".into(),
            };
        }
        if !delta.is_empty() || !predicted.expects_ax_change {
            TransitionCheck::Matched
        } else {
            TransitionCheck::Unexpected {
                reason: "No observable UI or frame delta after action".into(),
            }
        }
    }
}

#[cfg(test)]
mod tests;
