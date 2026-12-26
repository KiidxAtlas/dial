use super::*;
use crate::agent::NullUi;
use crate::agent::prompts::modes::goal::GUIDED_RULES;
use crate::config::types::{Config, Version};
use crate::llm::fake::{self, Script};
use crate::llm::provider::{Backend, ProviderKind};
use std::path::PathBuf;

fn sse_reply(text: &str) -> Script {
    let event = json!({"choices":[{"delta":{"content":text},"finish_reason":"stop"}]});
    Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

/// A reply with a usage report, so the turn's tokens reach the goal's budget.
fn sse_reply_with_usage(text: &str, input: u64, output: u64) -> Script {
    let event = json!({"choices":[{"delta":{"content":text},"finish_reason":"stop"}]});
    let usage = json!({"choices":[],"usage":{"prompt_tokens":input,"completion_tokens":output}});
    Script::Sse(format!(
        "data: {event}\n\ndata: {usage}\n\ndata: [DONE]\n\n"
    ))
}

fn sse_tool_call(name: &str, args: Value) -> Script {
    let event = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":format!("call_{name}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]},"finish_reason":"tool_calls"}]});
    Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

fn new_agent<'a>(config: &'a Config, url: &str, workspace: &std::path::Path) -> Agent<'a> {
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: format!("{url}/v1"),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    );
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    Agent::hermetic(config, backend, &version, workspace, None, None).unwrap()
}

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.txt"), "alpha\n").unwrap();
    dir
}

#[test]
fn rendering_preserves_literal_template_markers_in_objective() {
    let mut state = State::default();
    state.start(
        "Check <tag> & {{objective}} {{tokensUsed}} {{tokenBudget}} {{remainingTokens}} {{timeUsedSeconds}}",
        Some(100),
    );
    state.account(12, 3);
    let goal = state.goal.as_ref().unwrap();
    for (template, budget_state) in [
        (GOAL_MODE_ACTIVE, "Tokens remaining: 88"),
        (CONTINUATION, "Remaining tokens: 88"),
        (BUDGET_LIMIT, "12/100"),
    ] {
        let prompt = render(template, goal);
        assert!(prompt.contains("<objective>\nCheck &lt;tag&gt; &amp; {{objective}} {{tokensUsed}} {{tokenBudget}} {{remainingTokens}} {{timeUsedSeconds}}\n</objective>"));
        assert!(prompt.contains(budget_state), "{prompt}");
    }
}

#[test]
fn launch_modes_start_the_goal_and_set_launch_state() {
    let config = Config::default();
    let dir = tempfile::tempdir().unwrap();
    let mut agent = new_agent(&config, "http://127.0.0.1:9", dir.path());
    // The launch sequence `cli::mode_flags` applies for `--goal` with advisor and external thinking.
    agent.set_launch_modes(true, true);
    agent
        .goal_mutate(|goal| goal.start("ship it", None))
        .unwrap();
    let objective = agent
        .goal_mutate(|state| state.goal.as_ref().map(|goal| goal.objective.clone()))
        .unwrap();
    assert_eq!(objective.as_deref(), Some("ship it"));
    assert!(agent.advisor_enabled());
    assert!(agent.external_thinking_instruction().is_some());
}

fn messages(request: &[u8]) -> String {
    fake::body(request)["messages"].to_string()
}

fn coached_config(url: &str) -> Config {
    let mut config = Config::default();
    config.model_roles.insert(
        "coach".into(),
        crate::llm::model_config::ModelSelection {
            provider: "endpoint".into(),
            model: "coach-test".into(),
            base_url: Some(format!("{url}/v1")),
            ..Default::default()
        },
    );
    config
}

#[test]
fn coach_repairs_in_active_loop_and_reviews_local_evidence() {
    let server = fake::serve(vec![
        sse_tool_call("read", json!({"path":"missing.txt"})),
        sse_reply("The file was checked."),
        sse_reply(
            r#"{"gaps":[{"requirement":"inspect existing notes","evidence":1,"next_check":"read notes.txt"}]}"#,
        ),
        sse_tool_call("read", json!({"path":"notes.txt"})),
        sse_reply("Inspected notes: alpha."),
        sse_reply(r#"{"gaps":[]}"#),
    ]);
    let config = coached_config(&server.url);
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent.set_advisor(true);
    let report = agent.turn("Inspect existing notes", &mut NullUi).unwrap();
    assert_eq!(report.text, "Inspected notes: alpha.");
    assert_eq!(report.steps, 4, "coach requests do not start a new turn");
    let requests = server.requests();
    assert_eq!(requests.len(), 6);
    assert_eq!(fake::body(&requests[2])["model"], "coach-test");
    assert!(messages(&requests[2]).contains("missing.txt"));
    assert!(messages(&requests[3]).contains("read notes.txt"));
    assert!(messages(&requests[5]).contains("alpha"));
    assert!(
        !config.escalation.enabled,
        "advisor must not enable automatic escalation"
    );
}

#[test]
fn coach_finish_repairs_once_and_discloses_remaining_gaps() {
    let gap =
        r#"{"gaps":[{"requirement":"inspect notes","evidence":0,"next_check":"read notes.txt"}]}"#;
    let server = fake::serve(vec![
        sse_tool_call("finish", json!({"outcome":"completed","summary":"Done."})),
        sse_reply(gap),
        sse_reply("Inspected notes."),
        sse_reply(gap),
    ]);
    let mut config = coached_config(&server.url);
    // Keep the explicit finish-only offer stable in this hermetic fixture.
    config.image.auto = false;
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent.set_advisor(true);
    agent
        .push(json!({"role":"user","content":"Inspect notes"}))
        .unwrap();
    let mut backend = agent.backend.take().unwrap();
    let mut schemas = vec![crate::agent::outcome::completion::schema()];
    let (report, _) = agent
        .run_loop(
            &mut backend,
            &["finish".into()],
            &mut schemas,
            4,
            "Inspect notes",
            &mut NullUi,
        )
        .unwrap();
    assert!(
        report.text.contains("Unresolved coach findings"),
        "{}; tool results: {:?}",
        report.text,
        agent
            .session
            .messages()
            .iter()
            .filter(|m| m["role"] == "tool")
            .collect::<Vec<_>>()
    );
    assert_eq!(server.requests().len(), 4);
}

#[test]
fn accepted_finish_skips_live_advice_but_keeps_completion_review() {
    use crate::agent::outcome::completion::TurnOutcome;
    #[derive(Default)]
    struct CoachEvents(Vec<String>);
    impl crate::agent::Ui for CoachEvents {
        fn event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
            if event.kind == crate::agent::ui::ui_event::EventKind::Coach {
                self.0.push(event.text.clone());
            }
        }
    }
    for (outcome, expected) in [
        ("completed", TurnOutcome::Completed),
        ("blocked", TurnOutcome::Blocked),
        ("needs_input", TurnOutcome::NeedsInput),
    ] {
        let mut args = json!({"outcome":outcome,"summary":"Inspected notes."});
        if outcome != "completed" {
            args["reason"] = json!("Which file should be inspected next?");
        }
        // Spare malformed coach replies let a redundant live review run and fail visibly instead
        // of waiting on a closed server. Unused scripts are never awaited by this test.
        let server = fake::serve_chat_with_optional_probes(vec![
            sse_tool_call("finish", args),
            sse_reply("not JSON"),
            sse_reply("not JSON"),
        ]);
        let mut config = coached_config(&server.url);
        config.provider = Some("endpoint".into());
        config.model = "test".into();
        config.image.auto = false;
        let dir = workspace();
        let mut agent = new_agent(&config, &server.url, dir.path());
        // Exercise the live advisor, which is intentionally disabled in hermetic mode.
        agent.hermetic = false;
        agent.step_checks.observations = 1; // This fixture begins after the inspection.
        agent.set_advisor(true);
        agent
            .push(json!({"role":"user","content":"Inspect notes"}))
            .unwrap();
        let mut backend = agent.backend.take().unwrap();
        let mut schemas = vec![crate::agent::outcome::completion::schema()];
        let mut ui = CoachEvents::default();
        let (report, _) = agent
            .run_loop(
                &mut backend,
                &["finish".into()],
                &mut schemas,
                4,
                "Inspect notes",
                &mut ui,
            )
            .unwrap();
        assert_eq!(report.outcome, expected, "{outcome}");
        assert!(
            ui.0.iter().all(|event| !event.contains("round review")),
            "{outcome}: terminal finish started live advice: {:?}",
            ui.0
        );
        let completion_reviews =
            ui.0.iter()
                .filter(|event| event.starts_with("Coach review skipped"))
                .count();
        assert_eq!(
            completion_reviews,
            usize::from(outcome == "completed"),
            "{outcome}: {:?}",
            ui.0
        );
    }
}

#[test]
fn malformed_coach_review_does_not_loop_or_hide_original_reply() {
    let server = fake::serve(vec![sse_reply("Answer."), sse_reply("not JSON")]);
    let config = coached_config(&server.url);
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent.set_advisor(true);
    let report = agent.turn("Answer the question", &mut NullUi).unwrap();
    assert_eq!(report.text, "Answer.");
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn remote_coach_is_not_contacted_without_disclosure_opt_in() {
    let server = fake::serve(vec![sse_reply("Answer.")]);
    let config = coached_config("https://example.com");
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent.set_advisor(true);
    assert_eq!(
        agent.turn("Answer the question", &mut NullUi).unwrap().text,
        "Answer."
    );
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn coach_respects_readonly_approval_without_contacting_backend() {
    let server = fake::serve(vec![sse_reply("Answer.")]);
    let config = coached_config(&server.url);
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent.set_approval(crate::config::types::Approval::Readonly);
    agent.set_advisor(true);
    assert_eq!(
        agent.turn("Answer the question", &mut NullUi).unwrap().text,
        "Answer."
    );
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn coach_disabled_and_needs_input_do_not_start_repairs() {
    for (enabled, reply) in [(false, "Answer."), (true, "Needs input: which file?")] {
        let server = fake::serve(vec![sse_reply(reply)]);
        let config = coached_config(&server.url);
        let dir = workspace();
        let mut agent = new_agent(&config, &server.url, dir.path());
        agent.set_advisor(enabled);
        assert_eq!(
            agent.turn("Inspect notes", &mut NullUi).unwrap().text,
            reply
        );
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn coach_repair_does_not_refund_the_turn_step_budget() {
    let server = fake::serve(vec![
        sse_reply("Done."),
        sse_reply(
            r#"{"gaps":[{"requirement":"inspect notes","evidence":0,"next_check":"read notes.txt"}]}"#,
        ),
    ]);
    let mut config = coached_config(&server.url);
    config.harness.max_steps = 1;
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent.set_advisor(true);
    assert!(
        agent.turn("Inspect notes", &mut NullUi).is_err(),
        "hermetic step exhaustion must remain an error"
    );
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn exhausted_step_budget_skips_unusable_coach_request() {
    let server = fake::serve(vec![
        sse_tool_call("read", json!({"path":"missing.txt"})),
        sse_reply("Second turn."),
    ]);
    let mut config = coached_config(&server.url);
    config.harness.max_steps = 1;
    config.escalation.enabled = true;
    config.escalation.auto_after_failed_rounds = 1;
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    assert!(agent.turn("Inspect notes", &mut NullUi).is_err());
    // A second turn must get the next scripted response, not the first turn's coach.
    let next = agent.turn("Reply with Second turn.", &mut NullUi);
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(fake::body(&requests[1])["model"], "test");
    assert_eq!(next.unwrap().text, "Second turn.");
}

#[test]
fn automatic_coach_uses_observed_results_to_recover_during_turn() {
    let server = fake::serve(vec![
        sse_tool_call("read", json!({"path":"missing.txt"})),
        sse_reply("Try the existing notes.txt instead and inspect its contents."),
        sse_tool_call("read", json!({"path":"notes.txt"})),
        sse_reply("Notes contain alpha."),
    ]);
    let mut config = coached_config(&server.url);
    config.escalation.enabled = true;
    config.escalation.auto_after_failed_rounds = 1;
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    let report = agent.turn("Inspect notes", &mut NullUi).unwrap();
    assert_eq!(report.text, "Notes contain alpha.");
    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(fake::body(&requests[1])["model"], "coach-test");
    assert!(messages(&requests[1]).contains("missing.txt"));
    assert!(messages(&requests[2]).contains("Try the existing notes.txt"));
}

#[test]
fn goal_runs_two_continuations_then_completes_through_the_goal_tool() {
    for (resumed, cancelled) in [(false, false), (true, false), (true, true)] {
        let scripts = vec![
            sse_reply("started"),
            sse_tool_call("read", json!({"path": "notes.txt"})),
            sse_reply("checked the file"),
            sse_tool_call("read", json!({"path": "missing.txt"})),
            sse_reply("checked the missing file too"),
            sse_tool_call("goal", json!({"op": "complete"})),
            sse_reply("done"),
        ];
        let server = fake::serve(if cancelled { Vec::new() } else { scripts });
        let config = Config {
            model: "test".into(),
            endpoint: Some(crate::config::types::EndpointConfig {
                base_url: format!("{}/v1", server.url),
                api_key_env: None,
                headers: None,
                allow_insecure: false,
                protocol: None,
                account_id: None,
            }),
            ..Default::default()
        };
        let dir = workspace();
        let mut agent = new_agent(&config, &server.url, dir.path());
        agent
            .goal_mutate(|goal| goal.start("ship the parser", None))
            .unwrap();

        if resumed {
            let parked = agent
                .swap_session(crate::storage::session::Session::ephemeral())
                .unwrap();
            assert!(agent.modes().goal.goal.is_none());
            agent.swap_session(parked).unwrap();
        }
        agent
            .interrupt
            .store(cancelled, std::sync::atomic::Ordering::SeqCst);
        let report = if resumed {
            agent.turn_with_goal_preserving_interrupt("begin", &mut NullUi)
        } else {
            agent.turn("begin", &mut NullUi)
        }
        .unwrap();
        if cancelled {
            assert!(report.interrupted);
            assert!(
                server.requests().is_empty(),
                "cancelled send must not call the provider"
            );
            continue;
        }

        assert_eq!(report.text, "done");
        let goal = agent.modes().goal.goal.clone().unwrap();
        assert_eq!(goal.status, Status::Complete);
        let requests = server.requests();
        assert_eq!(
            requests.len(),
            7,
            "one user turn, three continuations, each with its follow-up reply"
        );
        let last = messages(requests.last().unwrap());
        assert_eq!(
            last.matches("goal_continuation").count(),
            3,
            "every continuation is sent to the model"
        );
        let offered: Vec<String> = fake::body(&requests[1])["tools"]
            .as_array()
            .map(|t| {
                t.iter()
                    .map(|x| x["function"]["name"].to_string())
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            offered.iter().any(|n| n == "\"goal\""),
            "goal tool is offered: {offered:?}"
        );
    }
}

#[test]
fn goal_stops_with_budget_limit_message_when_the_budget_is_spent() {
    let server = fake::serve(vec![
        sse_reply_with_usage("working", 40, 10),
        sse_reply("wrapping up"),
    ]);
    let config = Config::default();
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent
        .goal_mutate(|goal| goal.start("ship the parser", Some(20)))
        .unwrap();

    agent.turn("begin", &mut NullUi).unwrap();

    let goal = agent.modes().goal.goal.clone().unwrap();
    assert_eq!(goal.status, Status::BudgetLimited);
    assert!(
        goal.tokens_used >= 20,
        "turn usage counted: {}",
        goal.tokens_used
    );
    let requests = server.requests();
    assert_eq!(
        requests.len(),
        2,
        "one budget-limit turn, then the loop stops"
    );
    assert!(messages(requests.last().unwrap()).contains("goal_budget_limit"));
}

#[test]
fn a_blocked_turn_stops_goal_continuation_but_an_incomplete_one_continues() {
    use crate::agent::TurnOutcome;
    // Script exactly the expected requests: the fake server waits for every scripted one, and an
    // unexpected extra request is refused once the scripts run out.
    for (reply, expected) in [
        ("Blocked: the API key is missing.", 1),
        ("Incomplete: still need the key", 2),
    ] {
        let mut scripts = vec![sse_reply(reply)];
        if expected == 2 {
            scripts.push(sse_reply("continuing"));
        }
        let server = fake::serve(scripts);
        let config = Config::default();
        let dir = workspace();
        let mut agent = new_agent(&config, &server.url, dir.path());
        agent
            .goal_mutate(|goal| goal.start("ship the parser", None))
            .unwrap();
        let report = agent.turn("begin", &mut NullUi).unwrap();
        assert_eq!(
            server.requests().len(),
            expected,
            "{reply}: a blocker waits for the human; an incomplete turn may continue"
        );
        if expected == 1 {
            assert_eq!(report.outcome, TurnOutcome::Blocked);
            assert_eq!(
                agent.modes().goal.goal.clone().unwrap().status,
                Status::Active
            );
        }
    }
}

#[test]
fn guided_goal_asks_questions_before_any_goal_exists() {
    let server = fake::serve(vec![
        sse_reply("What command proves success?"),
        sse_tool_call(
            "goal",
            json!({"op": "create", "objective": "## Objective\nship the parser\n## Success criteria\ncargo test passes"}),
        ),
        sse_reply("Goal created."),
        sse_tool_call("goal", json!({"op": "complete"})),
        sse_reply("done"),
    ]);
    let config = Config::default();
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent.goal_mutate(|goal| goal.interview = true).unwrap();

    let question = agent.turn("ship the parser", &mut NullUi).unwrap();

    assert_eq!(question.text, "What command proves success?");
    assert!(
        agent.modes().goal.goal.is_none(),
        "no goal before the interview finishes"
    );
    assert!(
        agent.modes().goal.interview,
        "the interview continues while no tool call is made"
    );

    agent.turn("cargo test passes", &mut NullUi).unwrap();

    let goal = agent.modes().goal.goal.clone().unwrap();
    assert_eq!(goal.status, Status::Complete);
    assert!(goal.objective.starts_with("## Objective"));
    assert!(!agent.modes().goal.interview);
    let requests = server.requests();
    assert_eq!(
        requests.len(),
        5,
        "question, create, follow-up, continuation that completes, final reply"
    );
    assert!(messages(&requests[0]).contains("ship the parser"));
    // Mode guidance travels as ambient context, not inside the admitted user text.
    let guided = json!(GUIDED_RULES).to_string();
    assert!(messages(&requests[0]).contains(&guided[1..guided.len() - 1]));
}

#[test]
fn human_edits_preserve_budget_and_refuse_replacement_by_interview_while_live() {
    let started = Edit::Set {
        objective: "ship the parser",
        token_budget: NonZeroU64::new(10),
    }
    .prepare(&State::default())
    .unwrap();
    assert_eq!(started.prompt.as_deref(), Some("ship the parser"));
    let mut state = started.next;
    state.account(10, 0);
    assert_eq!(state.goal.as_ref().unwrap().status, Status::BudgetLimited);

    let raised = Edit::Budget(NonZeroU64::new(20)).prepare(&state).unwrap();
    assert_eq!(raised.prompt.as_deref(), Some("/goal budget 20"));
    assert_eq!(state.goal.as_ref().unwrap().token_budget, Some(10));
    let paused = Edit::Pause.prepare(&raised.next).unwrap().next;
    assert!(matches!(
        Edit::Guided("replace").prepare(&paused),
        Err(EditRefusal::ExistingGoal)
    ));
    let resumed = Edit::Resume.prepare(&paused).unwrap().next;
    assert_eq!(resumed.goal.as_ref().unwrap().status, Status::Active);
    let dropped = Edit::Drop.prepare(&resumed).unwrap().next;
    assert!(Edit::Resume.prepare(&dropped).is_err());
    assert!(Edit::Budget(None).prepare(&dropped).is_err());
    let interview = Edit::Guided("replace").prepare(&dropped).unwrap();
    assert_eq!(interview.prompt.as_deref(), Some("replace"));
    assert!(interview.next.interview);
}

#[test]
fn completed_goal_stops_counting_usage() {
    let mut state = State::default();
    state.start("ship the parser", None);
    state.account(10, 1);
    state.tool(&json!({"op": "complete"})).unwrap();
    state.account(500, 5);
    assert_eq!(state.goal.as_ref().unwrap().tokens_used, 10);
}

#[test]
fn interview_survives_grounding_tool_calls_and_ends_only_at_create() {
    let mut state = State {
        interview: true,
        ..Default::default()
    };
    let todo = TodoList::new();
    // A grounding read, then a user reply: the next request still offers `goal`.
    state.record(
        "read",
        &json!({"path": "Cargo.toml"}),
        &ToolOutput::ok("[package]".to_owned()),
    );
    assert!(state.follow_up(false, false, &mut None, &todo).is_none());
    assert!(state.interview);
    assert!(state.tool_offered());
    // A failed create keeps the interview open too.
    assert!(state.tool(&json!({"op": "create"})).is_err());
    assert!(state.tool_offered());
    // A successful create ends it.
    state
        .tool(&json!({"op": "create", "objective": "ship the parser"}))
        .unwrap();
    assert!(!state.interview);
}

#[test]
fn paused_goal_cannot_be_completed_without_resuming() {
    let mut state = State::default();
    state.start("ship the parser", None);
    state.pause().unwrap();
    assert!(state.tool(&json!({"op": "complete"})).is_err());
    assert_eq!(state.goal.as_ref().unwrap().status, Status::Paused);
    state.resume().unwrap();
    state.tool(&json!({"op": "complete"})).unwrap();
    assert_eq!(state.goal.as_ref().unwrap().status, Status::Complete);
}

#[test]
fn unchanged_boundary_is_advisory_and_leaves_the_repeated_activity_stall_rule_intact() {
    let mut state = State::default();
    state.start("ship the parser", None);
    let todo = TodoList::new();
    let ok = ToolOutput::ok("ok".to_owned());
    let mut previous = None;
    state.observe_progress(json!({"deliverables":[]}));
    state.record("read", &json!({"path":"a"}), &ok);
    let first = state
        .follow_up(false, true, &mut previous, &todo)
        .unwrap()
        .0;
    assert!(!first.contains(crate::agent::prompts::modes::goal::UNCHANGED_PROGRESS));

    // Same boundary with distinct activity: advisory notice, and the continuation still runs.
    state.observe_progress(json!({"deliverables":[]}));
    state.record("read", &json!({"path":"b"}), &ok);
    let second = state
        .follow_up(false, true, &mut previous, &todo)
        .unwrap()
        .0;
    assert!(second.ends_with(crate::agent::prompts::modes::goal::UNCHANGED_PROGRESS));

    // Identical activity after an unchanged boundary is still the existing stall stop.
    state.observe_progress(json!({"deliverables":[]}));
    state.record("read", &json!({"path":"b"}), &ok);
    assert!(state.follow_up(false, true, &mut previous, &todo).is_none());

    // A changed boundary clears the advisory notice.
    state.observe_progress(json!({"deliverables":["parser passes"]}));
    state.record("read", &json!({"path":"c"}), &ok);
    let changed = state
        .follow_up(false, true, &mut previous, &todo)
        .unwrap()
        .0;
    assert!(!changed.contains(crate::agent::prompts::modes::goal::UNCHANGED_PROGRESS));
}

#[test]
fn legacy_serialized_goal_state_restores_without_newer_fields() {
    let empty: State = serde_json::from_value(json!({})).unwrap();
    assert!(empty.goal.is_none() && !empty.interview);

    let legacy = json!({"goal":{"id":"goal-1","objective":"ship the parser","status":"active",
        "token_budget":null,"tokens_used":3,"time_used_secs":1}});
    let state: State = serde_json::from_value(legacy).unwrap();
    assert!(state.running());
    assert!(!state.interview);
    assert!(state.budget_reported_for.is_none());
    assert_eq!(state.goal.as_ref().unwrap().tokens_used, 3);
    let again: State = serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
    assert_eq!(again.goal, state.goal);
}

#[test]
fn goal_continuations_carry_the_admitted_instruction_as_context_not_as_a_new_instruction() {
    let server = fake::serve(vec![
        sse_reply("started"),
        sse_tool_call("goal", json!({"op": "complete"})),
        sse_reply("done"),
    ]);
    let config = Config::default();
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent
        .goal_mutate(|goal| goal.start("ship the parser", None))
        .unwrap();

    agent.turn("begin", &mut NullUi).unwrap();

    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    let continuation = messages(&requests[1]);
    assert!(continuation.contains("goal_continuation"));
    assert!(continuation.contains("Runtime-recorded admitted user messages"));
    assert!(continuation.contains("user_turn"));
    let control = agent.session.control_state();
    assert_eq!(control["current_instruction"], "begin");
    assert_eq!(control["user_intent"]["latest"]["text"], "begin");
    assert_eq!(control["user_intent"]["latest"]["kind"], "user_turn");
    assert!(
        !control["user_intent"]
            .to_string()
            .contains("goal_continuation")
    );
}

#[derive(Default)]
struct AmendOnFirstPoll {
    amendment: Option<String>,
}
impl Ui for AmendOnFirstPoll {
    fn take_steering(&mut self) -> Vec<String> {
        self.amendment.take().into_iter().collect()
    }
}

#[test]
fn admitted_steering_amendment_stays_latest_through_goal_continuations_and_keeps_the_original() {
    let server = fake::serve(vec![
        sse_reply("started"),
        sse_reply("continuing with the amendment"),
    ]);
    let config = Config::default();
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent
        .goal_mutate(|goal| goal.start("ship the parser", None))
        .unwrap();
    // Explicit steering is polled after the original user turn is admitted, including for
    // this hermetic agent, which does not emit streaming request-finished callbacks.
    let mut ui = AmendOnFirstPoll {
        amendment: Some("use the v2 parser instead".into()),
    };

    agent.turn("ship the parser", &mut ui).unwrap();

    let control = agent.session.control_state();
    let intent = &control["user_intent"];
    assert_eq!(intent["latest"]["text"], "use the v2 parser instead");
    assert_eq!(intent["latest"]["kind"], "user_steering");
    assert_eq!(intent["earlier"][0]["text"], "ship the parser");
    assert_eq!(intent["earlier"][0]["kind"], "user_turn");
    assert_eq!(control["current_instruction"], "use the v2 parser instead");
    assert!(!intent.to_string().contains("goal_continuation"));

    // The continuation that follows the amendment carries both the original and the amendment.
    let continuation = server
        .requests()
        .into_iter()
        .map(|request| messages(&request))
        .find(|body| body.contains("goal_continuation"))
        .expect("a goal continuation was sent");
    assert!(continuation.contains("ship the parser"));
    assert!(continuation.contains("use the v2 parser instead"));
    assert!(continuation.contains("user_steering"));
}

#[test]
fn active_goal_keeps_raw_literal_admitted_text_and_sends_goal_context_separately() {
    let server = fake::serve(vec![
        sse_reply("working"),
        sse_tool_call("goal", json!({"op": "complete"})),
        sse_reply("done"),
    ]);
    let config = Config::default();
    let dir = workspace();
    let mut agent = new_agent(&config, &server.url, dir.path());
    agent
        .goal_mutate(|goal| goal.start("ship A & B < C > D", None))
        .unwrap();

    agent.turn("ship A & B < C > D", &mut NullUi).unwrap();

    // The admitted message is recorded verbatim: no escaping, no rendered harness prompt.
    let control = agent.session.control_state();
    assert_eq!(
        control["user_intent"]["latest"]["text"],
        "ship A & B < C > D"
    );
    assert_eq!(control["current_instruction"], "ship A & B < C > D");

    // The active goal context is sent as its own (escaped) objective block alongside the message.
    let requests = server.requests();
    let first = messages(&requests[0]);
    assert!(first.contains("ship A & B < C > D"));
    assert!(first.contains("ship A &amp; B &lt; C &gt; D"));
}

#[test]
fn inactive_goals_do_not_attach_active_work_guidance_to_a_new_user_turn() {
    for status in [Status::Paused, Status::BudgetLimited] {
        let server = fake::serve(vec![sse_reply("Here is the status.")]);
        let config = Config::default();
        let dir = workspace();
        let mut agent = new_agent(&config, &server.url, dir.path());
        agent
            .goal_mutate(|state| {
                state.start("ship the parser", Some(20));
                let goal = state.goal.as_mut().unwrap();
                goal.status = status;
                // A budget wrap-up already ran; this turn answers a new user question.
                state.budget_reported_for = Some(goal.id.clone());
            })
            .unwrap();

        agent.turn("What changed?", &mut NullUi).unwrap();

        let requests = server.requests();
        assert_eq!(requests.len(), 1, "{status:?}");
        assert!(
            !messages(&requests[0]).contains("Goal mode active."),
            "{status:?}"
        );
        assert_eq!(agent.modes().goal.goal.as_ref().unwrap().status, status);
        assert_eq!(
            agent.session.control_state()["user_intent"]["latest"]["text"],
            "What changed?"
        );
    }
}

#[test]
fn goal_turns_mirror_progress_to_the_configured_workspace_file_only() {
    for configured in [true, false] {
        let server = fake::serve(vec![
            sse_tool_call(
                "todo",
                json!({"op":"append","tasks":[{"content":"Write the lexer"}]}),
            ),
            sse_reply("blocked on the grammar"),
        ]);
        let mut config = Config::default();
        if configured {
            config.goal.progress_file = ".dial/progress.md".into();
        }
        let dir = workspace();
        let mut agent = new_agent(&config, &server.url, dir.path());
        agent
            .goal_mutate(|goal| goal.start("ship the parser", None))
            .unwrap();
        // One user turn; the continuation that follows has no scripted reply and is not needed.
        let _ = agent
            .goal_turn("begin", &mut NullUi, TurnOrigin::User, true)
            .unwrap();
        let path = dir.path().join(".dial/progress.md");
        if configured {
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains("ship the parser"), "{text}");
            assert!(text.contains("Write the lexer"), "{text}");
        } else {
            assert!(!path.exists());
        }
    }
}

#[test]
fn edits_queued_on_a_snapshot_apply_to_the_live_goal_in_order() {
    let mut live = State::default();
    live.start("ship it", None);
    let snapshot = live.clone();
    let paused = snapshot.queue(Edit::Pause).unwrap();
    assert_eq!(paused.goal.unwrap().status, Status::Paused);
    // The running turn still sees the applied goal.
    assert!(live.running());
    // Later edits are checked against what is already queued.
    assert!(snapshot.queue(Edit::Pause).is_err());
    snapshot.queue(Edit::Budget(NonZeroU64::new(500))).unwrap();

    live.account(10, 1);
    assert!(live.apply_queued());
    let goal = live.goal.clone().unwrap();
    assert_eq!(
        (goal.status, goal.token_budget, goal.tokens_used),
        (Status::Paused, Some(500), 10)
    );
    assert!(!live.apply_queued());
}
