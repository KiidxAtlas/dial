use super::*;
use crate::agent::run::coordination::tests::with_agent;
use crate::tools::integrations::ext::{Tool, ToolContext, ToolEvent};
use std::sync::Mutex;

/// Stands in for the job owner: reports queued events once, like the real drain.
struct Jobs(Mutex<Vec<ToolEvent>>);
impl Tool for Jobs {
    fn name(&self) -> &str {
        "bg"
    }
    fn schema(&self) -> Value {
        crate::runtime::schema::tool_schema("bg", "test jobs", json!({}), &[])
    }
    fn needs_approval(&self, _: &Value) -> bool {
        true
    }
    fn call(&self, _: &ToolContext, _: &Value) -> ToolOutput {
        unreachable!()
    }
    fn drain_notifications(&self) -> Vec<ToolEvent> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

fn settled(outcome: TurnOutcome, interrupted: bool) -> Result<TurnReport> {
    Ok(TurnReport {
        text: String::new(),
        outcome,
        interrupted,
        steps: 0,
        trajectory: None,
    })
}

/// A finished user turn whose job then reports `kind` while the session is idle.
fn idle_with_job(agent: &mut Agent<'_>, kind: &str, result: &Result<TurnReport>) {
    let mut state = agent.session.control_state();
    state["current_instruction"] = json!("Run the build and report.");
    agent.session.set_control_state(state).unwrap();
    agent.ext = crate::tools::integrations::ext::Registry::default();
    agent.ext.register(Arc::new(Jobs(Mutex::new(vec![ToolEvent {
        kind: kind.into(),
        name: "build".into(),
        text: "exited 0".into(),
        artifact: None,
    }]))));
    agent.work_wake_turn_started(TurnOrigin::User);
    agent.work_wake_turn_settled(TurnOrigin::User, result);
}

#[test]
fn only_settled_work_after_an_uninterrupted_turn_wakes_the_session() {
    for (label, kind, result, wakes) in [
        (
            "completed",
            "complete",
            settled(TurnOutcome::Completed, false),
            true,
        ),
        (
            "answered",
            "complete",
            settled(TurnOutcome::Answered, false),
            true,
        ),
        (
            "stopped on request",
            "stopped",
            settled(TurnOutcome::Completed, false),
            false,
        ),
        (
            "interrupted",
            "complete",
            settled(TurnOutcome::Interrupted, true),
            false,
        ),
        (
            "failed",
            "complete",
            settled(TurnOutcome::Failed, false),
            false,
        ),
        (
            "errored",
            "complete",
            Err(anyhow::anyhow!("offline")),
            false,
        ),
    ] {
        with_agent("[coordination]\nenabled=false", |agent| {
            idle_with_job(agent, kind, &result);
            assert_eq!(agent.work_wake_pending(&mut NullUi), wakes, "{label}");
            agent.pump_subagents(&mut NullUi);
            assert!(
                agent
                    .background
                    .notices
                    .iter()
                    .any(|n| n.contains("build finished")),
                "{label}: the result still reaches the next request"
            );
        });
    }
}

#[test]
fn a_stalled_worker_wakes_the_session_once() {
    with_agent("[coordination]\nenabled=false", |agent| {
        idle_with_job(agent, "stopped", &settled(TurnOutcome::Completed, false));
        assert!(!agent.work_wake_pending(&mut NullUi));
        agent.background.notices.clear();
        let _body = crate::agent::workers::live_tasks::tests::running_job(
            &mut agent.live_tasks,
            "task-1",
            json!({"id":"task-1", "status":"running", "started_ms":1}),
        );
        for _ in 0..2 {
            assert!(agent.work_wake_pending(&mut NullUi));
            let notices = &agent.background.notices;
            assert!(
                matches!(notices.as_slice(), [one] if one.contains("worker_stall") && one.contains("task-1")),
                "{notices:?}"
            );
        }
    });
}

#[test]
fn cancel_budget_and_cooldown_bound_wakes() {
    with_agent("[coordination]\nenabled=false", |agent| {
        idle_with_job(agent, "complete", &settled(TurnOutcome::Completed, false));
        let now = Instant::now();
        assert!(agent.work_wake_pending_at(&mut NullUi, now));

        agent.work_wake.last_wake = Some(now);
        assert!(!agent.work_wake_pending_at(&mut NullUi, now));
        assert_eq!(
            agent.work_wakeup_interval(),
            Some(POLL),
            "polls through the cooldown"
        );
        assert!(agent.work_wake_pending_at(&mut NullUi, now + COOLDOWN));

        agent.work_wake.remaining = 0;
        assert!(!agent.work_wake_pending_at(&mut NullUi, now + COOLDOWN));
        agent.work_wake.remaining = 1;
        agent.cancel_work_wake();
        assert!(!agent.work_wake_pending_at(&mut NullUi, now + COOLDOWN));
        assert!(agent.resume_from_work(&mut NullUi).is_err());
    });
}

#[test]
fn a_wake_delivers_the_result_once_and_keeps_the_instruction() {
    let event =
        json!({"choices":[{"delta":{"content":"The build passed."},"finish_reason":"stop"}]});
    let server = llm::fake::serve(vec![llm::fake::Script::Sse(format!(
        "data: {event}\n\ndata: [DONE]\n\n"
    ))]);
    with_agent("", |agent| {
        agent.modes.skillful = Some(false);
        idle_with_job(agent, "complete", &settled(TurnOutcome::Completed, false));
        assert!(agent.work_wake_pending(&mut NullUi));
        agent.backend = Some(Backend::new(
            ProviderKind::Endpoint {
                base_url: format!("{}/v1", server.url),
                model: "test".into(),
                api_key: None,
            },
            PathBuf::new(),
            5,
        ));
        let report = agent.resume_from_work(&mut NullUi).unwrap();
        assert_eq!(report.text, "The build passed.");
        assert_eq!(
            agent.session.control_state()["current_instruction"],
            "Run the build and report."
        );
        assert_eq!(agent.work_wake.remaining, MAX_WAKES - 1);
        assert!(!agent.work_wake_pending_at(&mut NullUi, Instant::now() + COOLDOWN));
    });
    let body = llm::fake::body(&server.requests()[0]).to_string();
    assert_eq!(body.matches("[background job build finished]").count(), 1);
    assert_eq!(
        body.matches(r#"<dial-notice kind=\"work_settled\">"#)
            .count(),
        1
    );
}
