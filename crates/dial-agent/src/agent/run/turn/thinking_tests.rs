use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
use crate::llm::profiles::{ModelCapabilities, ModelProfile, ReasoningEffort};

fn profile() -> ModelProfile {
    ModelProfile {
        capabilities: ModelCapabilities {
            reasoning_efforts: vec![ReasoningEffort::Low, ReasoningEffort::Medium],
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn decision_advice_seeds_auto_effort_once_for_an_explicit_role() {
    let server = llm::fake::serve(vec![llm::fake::json(
        200,
        &json!({"answers":{"choice":{"choice":"medium"}}}),
    )]);
    let overlay = format!(
        "thinking_auto=true\n[model_roles.decision]\nprovider='omni'\nmodel='d1-omni-2b'\nbase_url='{}'",
        server.url
    );
    with_agent(&overlay, |agent| {
        let prompt = "Investigate parser failures";
        agent
            .session
            .set_control_state(json!({"current_instruction":prompt}))
            .unwrap();
        let mut backend = agent.backend.take().unwrap();
        let mut turn = agent
            .begin_turn(&mut backend, &[], 10, prompt, &mut NullUi)
            .unwrap();
        agent.resolve_turn_effort(&mut turn, Some(&profile()));
        assert_eq!(turn.turn_effort, Some(ReasoningEffort::Medium));
        assert_eq!(
            crate::judgment::cached_turn_thinking(
                &agent.auth_config,
                &agent.config.user_dir,
                prompt
            )
            .as_deref(),
            Some("medium")
        );
        agent.backend = Some(backend);
    });
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn auto_thinking_miss_never_contacts_the_judge() {
    let reply = json!({"choices":[{"message":{"role":"assistant","content":"{\"choice\":\"medium\"}"},"finish_reason":"stop"}]});
    let server = llm::fake::serve(vec![llm::fake::json(200, &reply)]);
    with_agent(
        "thinking_auto=true\n[assistance]\nlean_local=false",
        |agent| {
            agent.auth_config.provider = Some("lm-studio".into());
            agent.auth_config.endpoint = Some(
                serde_json::from_value(json!({
                    "base_url": format!("{}/v1", server.url)
                }))
                .unwrap(),
            );
            agent
                .session
                .set_control_state(json!({"current_instruction": "fix the bug"}))
                .unwrap();
            let mut backend = agent.backend.take().unwrap();
            let mut ui = NullUi;
            let mut turn = agent
                .begin_turn(&mut backend, &[], 10, "fix the bug", &mut ui)
                .unwrap();
            assert!(turn.pending_thinking.is_some());
            agent.resolve_turn_effort(&mut turn, None);
            agent.resolve_turn_effort(&mut turn, Some(&ModelProfile::default()));
            assert!(
                turn.pending_thinking.is_some(),
                "a supported fallback must retain its opportunity"
            );
            agent.resolve_turn_effort(&mut turn, Some(&profile()));
            assert_eq!(turn.turn_effort, None);
            assert_eq!(agent.last_auto_thinking.as_deref(), None);
            // Ordinary steps and repair/stop-hook rounds retain this same turn state.
            for _ in 0..3 {
                agent.resolve_turn_effort(&mut turn, Some(&profile()));
            }
            assert!(turn.pending_thinking.is_none());
            assert_only_explicit_judgment(agent, &server, 1);
            agent.backend = Some(backend);
        },
    );
}

#[test]
fn auto_thinking_reuses_a_cache_hit_then_clears_it_for_a_different_prompt() {
    let reply = json!({"choices":[{"message":{"role":"assistant","content":"{\"choice\":\"medium\"}"},"finish_reason":"stop"}]});
    let server = llm::fake::serve(vec![
        llm::fake::json(200, &reply),
        llm::fake::json(200, &reply),
    ]);
    with_agent("thinking_auto=true", |agent| {
        agent.auth_config.provider = Some("lm-studio".into());
        agent.auth_config.endpoint = Some(
            serde_json::from_value(json!({ "base_url": format!("{}/v1", server.url) })).unwrap(),
        );
        // An explicit judgment seeds the same persisted cache used by older foreground turns.
        crate::judgment::judge_turn_thinking(
            &agent.auth_config,
            &agent.config.user_dir,
            "fix the parser",
            None,
            agent.interrupt.clone(),
        )
        .unwrap();

        let mut backend = agent.backend.take().unwrap();
        let mut ui = NullUi;
        for (prompt, expected) in [("fix the parser", Some("medium")), ("fix the lexer", None)] {
            agent
                .session
                .set_control_state(json!({"current_instruction": prompt}))
                .unwrap();
            let mut turn = agent
                .begin_turn(&mut backend, &[], 10, prompt, &mut ui)
                .unwrap();
            agent.resolve_turn_effort(&mut turn, Some(&profile()));
            assert_eq!(turn.turn_effort, expected.map(|_| ReasoningEffort::Medium));
            assert_eq!(agent.last_auto_thinking(), expected);
        }
        assert_only_explicit_judgment(agent, &server, 2);
        agent.backend = Some(backend);
    });
}

// The fake waits for all scripted requests. Use an explicit probe to consume the last
// script and check it was not consumed by automatic effort instead.
fn assert_only_explicit_judgment(agent: &Agent<'_>, server: &llm::fake::Fake, requests: usize) {
    let probe = "explicit test probe";
    crate::judgment::judge_turn_thinking(
        &agent.auth_config,
        &agent.config.user_dir,
        probe,
        None,
        agent.interrupt.clone(),
    )
    .unwrap();
    let seen = server.requests();
    assert_eq!(seen.len(), requests);
    assert!(
        llm::fake::body(seen.last().unwrap())
            .to_string()
            .contains(probe)
    );
}

#[test]
fn auto_thinking_respects_exclusions_and_cancellation() {
    with_agent("thinking_auto=true", |agent| {
        let mut backend = agent.backend.take().unwrap();
        let mut ui = NullUi;
        for external in [false, true] {
            agent.hermetic = !external;
            agent.modes.launch.external_thinking = external;
            let mut turn = agent
                .begin_turn(&mut backend, &[], 10, "question", &mut ui)
                .unwrap();
            assert!(turn.pending_thinking.is_none());
            agent.resolve_turn_effort(&mut turn, Some(&profile()));
            assert!(turn.turn_effort.is_none());
        }
        agent.hermetic = false;
        agent.modes.launch.external_thinking = false;
        let mut turn = agent
            .begin_turn(&mut backend, &[], 10, "question", &mut ui)
            .unwrap();
        // Cancellation consumes the pending choice before reading the cache.
        agent
            .interrupt
            .store(true, std::sync::atomic::Ordering::SeqCst);
        agent.resolve_turn_effort(&mut turn, Some(&profile()));
        assert!(turn.pending_thinking.is_none());
        assert!(turn.turn_effort.is_none());
        agent.resolve_turn_effort(&mut turn, Some(&profile()));
        agent.backend = Some(backend);
    });
}
