use super::*;
use crate::computer::desktop::error::DesktopError;
use parking_lot::Mutex;

struct FakeExecutor {
    states: Mutex<Vec<UiObservation>>,
    executed: Mutex<Vec<ProposedAction>>,
    interrupt_on_action: bool,
}

impl FakeExecutor {
    fn new(states: Vec<UiObservation>) -> Self {
        Self {
            states: Mutex::new(states),
            executed: Mutex::new(Vec::new()),
            interrupt_on_action: false,
        }
    }
}

impl System1Executor for FakeExecutor {
    fn capture_observation(&self, _target_window_id: Option<&str>) -> CoreResult<UiObservation> {
        let mut states = self.states.lock();
        if states.len() > 1 {
            Ok(states.remove(0))
        } else {
            Ok(states.first().cloned().unwrap_or_default())
        }
    }

    fn execute_action(&self, action: &ProposedAction) -> CoreResult<ActionOutcome> {
        self.executed.lock().push(action.clone());
        if self.interrupt_on_action {
            return Err(DesktopError::cancelled(
                "physical input interrupted foreground control",
            ));
        }
        Ok(ActionOutcome::Verified)
    }
}

#[derive(Default)]
struct RecordingOverlay {
    updates: Mutex<Vec<DesktopOverlayState>>,
}

impl OverlaySink for RecordingOverlay {
    fn update(&self, state: DesktopOverlayState) {
        self.updates.lock().push(state);
    }
}

fn button(ref_id: &str, title: &str) -> CompactAxNode {
    CompactAxNode {
        ref_id: ref_id.into(),
        role: "AXButton".into(),
        title: Some(title.into()),
        value: None,
        enabled: true,
        focused: false,
        selected: None,
        bounds: Some(Rect {
            x: 100,
            y: 200,
            width: 80,
            height: 32,
        }),
    }
}

fn obs(window_title: &str, nodes: Vec<CompactAxNode>) -> UiObservation {
    UiObservation {
        snapshot: UiStateSnapshot {
            captured_at_ms: 1,
            window_id: Some("w1".into()),
            app: Some("Mail".into()),
            window_title: Some(window_title.into()),
            window_bounds: None,
            frame_sha256: None,
            frame_rel_path: None,
            ax_nodes: nodes,
        },
        frame_png: Some(window_title.as_bytes().to_vec()),
    }
}

#[test]
fn system1_pauses_before_consequential_action_and_emits_risk_overlay() {
    let executor = FakeExecutor::new(vec![obs("Compose", vec![button("b1", "Send Email")])]);
    let overlay = Arc::new(RecordingOverlay::default());
    let runner = System1Runner::new(AxHeuristicWorldModel, executor)
        .with_config(System1Config {
            max_steps: 2,
            step_interval: Duration::ZERO,
            risk_approval_timeout: Duration::ZERO,
            auto_approve_consequential: false,
            min_confidence: 50,
        })
        .with_overlay(overlay.clone());

    let outcome = runner
        .run(System1Goal {
            session_id: "s1".into(),
            instruction: "Click Send Email".into(),
            target_window_id: Some("w1".into()),
            steering_history: Vec::new(),
        })
        .expect("run");

    assert!(matches!(
        outcome,
        System1Outcome::PausedForRisk {
            step_id: 1,
            predicted: PredictedTransition {
                risk: RiskClass::Consequential,
                ..
            },
            ..
        }
    ));
    let modes: Vec<_> = overlay.updates.lock().iter().map(|u| u.mode).collect();
    assert!(modes.contains(&OverlayMode::PausedForRisk));
}

#[test]
fn system1_accepts_mid_flight_steering_redirect_and_records_trajectory() {
    let dir = tempfile::tempdir().expect("tempdir");
    let recorder = Arc::new(TrajectoryRecorder::open(dir.path()).expect("recorder"));
    let steering = SteeringChannel::new();
    // Redirect from "Send Email" to "Save Draft" before step 1 runs.
    steering.push(SteeringDirective::Redirect {
        instruction: "Click Save Draft".into(),
        source: SteeringSource::Voice,
    });

    let executor = FakeExecutor::new(vec![
        obs(
            "Compose",
            vec![button("b1", "Send Email"), button("b2", "Save Draft")],
        ),
        obs("Compose — Saved", vec![button("b1", "Send Email")]),
    ]);
    let runner = System1Runner::new(AxHeuristicWorldModel, executor)
        .with_config(System1Config {
            max_steps: 1,
            step_interval: Duration::ZERO,
            ..System1Config::default()
        })
        .with_steering(steering)
        .with_recorder(recorder.clone());

    let outcome = runner
        .run(System1Goal {
            session_id: "s2".into(),
            instruction: "Click Send Email".into(),
            target_window_id: Some("w1".into()),
            steering_history: Vec::new(),
        })
        .expect("run");

    let System1Outcome::StepBudgetExhausted { steps } = outcome else {
        panic!("expected 1 executed step, got {outcome:?}");
    };
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].action.element_ref.as_deref(), Some("b2"));
    assert!(steps[0].steered);
    assert_eq!(steps[0].check, TransitionCheck::Matched);
    assert_eq!(recorder.step_count(), 1);
}

#[test]
fn system1_yields_cleanly_on_user_input_interrupt() {
    let mut executor = FakeExecutor::new(vec![obs("Editor", vec![button("b1", "Save Draft")])]);
    executor.interrupt_on_action = true;
    let overlay = Arc::new(RecordingOverlay::default());
    let runner = System1Runner::new(AxHeuristicWorldModel, executor)
        .with_config(System1Config {
            max_steps: 2,
            step_interval: Duration::ZERO,
            ..System1Config::default()
        })
        .with_overlay(overlay.clone());

    let outcome = runner
        .run(System1Goal {
            session_id: "s3".into(),
            instruction: "Press Save Draft".into(),
            target_window_id: Some("w1".into()),
            steering_history: Vec::new(),
        })
        .expect("run");

    assert!(matches!(outcome, System1Outcome::UserInterrupted { .. }));
    assert_eq!(
        overlay.updates.lock().last().map(|u| u.mode),
        Some(OverlayMode::YieldedToUser)
    );
}
