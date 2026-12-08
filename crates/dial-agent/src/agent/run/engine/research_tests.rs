use super::*;
use serde_json::json;

fn observation(engine: &mut Engine, workspace: &Workspace, index: usize) {
    let call = crate::llm::ToolCall {
        id: format!("observation-{index}"),
        name: "read".into(),
        arguments: json!({"path":format!("source-{index}.txt")}),
        malformed_arguments: false,
    };
    let mut output = ToolOutput::ok(format!("source evidence {index}"));
    engine.settle(workspace, &call, &mut output, Default::default(), |_| true);
    engine.research_round();
}

#[test]
fn compaction_and_auto_continuations_keep_research_progress_but_steering_resets_it() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    for index in 0..27 {
        observation(&mut engine, &workspace, index);
        engine.evidence_compacted();
        engine.transition(RecoveryTransition::AutomaticContinue);
        engine.transition(RecoveryTransition::DirectedContinue);
    }
    assert!(engine.research_exhausted(true));
    for transition in [
        RecoveryTransition::Steering,
        RecoveryTransition::Coordination,
    ] {
        engine.transition(transition);
        assert!(!engine.research_exhausted(true));
        assert!(engine.research_cue(true).is_none());
        for index in 0..27 {
            observation(&mut engine, &workspace, index);
        }
        assert!(engine.research_exhausted(true));
    }
}

fn response(
    text: &str,
    call: Option<(usize, &str, serde_json::Value)>,
) -> crate::llm::fake::Script {
    let mut delta = json!({"content":text});
    let reason = if let Some((id, name, args)) = call {
        delta["tool_calls"] = json!([{"index":0,"id":format!("observation-{id}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]);
        "tool_calls"
    } else {
        "stop"
    };
    let event = json!({"choices":[{"delta":delta,"finish_reason":reason}]});
    crate::llm::fake::Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

#[test]
fn parent_research_cue_preserves_tool_dispatch_and_bounds_long_observation_runs() {
    use crate::agent::*;
    let answer = "The 25 source files contain distinct numbered evidence. Runtime behavior was not exercised.";
    for (observation_rounds, expected) in
        [(25, TurnOutcome::Completed), (27, TurnOutcome::Incomplete)]
    {
        let mut scripts: Vec<_> = (0..observation_rounds)
            .map(|index| {
                response(
                    "",
                    Some((index, "read", json!({"path":format!("source-{index}.txt")}))),
                )
            })
            .collect();
        if expected == TurnOutcome::Completed {
            scripts.push(response(answer, None));
        }
        // The parent queries local server facts after the first reply; cache a valid answer.
        scripts.insert(1, llm::fake::json(200, &json!({"total_slots":1})));
        let server = llm::fake::serve(scripts);
        crate::agent::run::tool_exposure::default_offer_tests::with_agent(
            "[compaction]\nenabled=false",
            |agent| {
                for index in 0..observation_rounds {
                    std::fs::write(
                        agent.workspace.root().join(format!("source-{index}.txt")),
                        format!("source evidence {index}\n"),
                    )
                    .unwrap();
                }
                agent.backend = Some(Backend::new(
                    ProviderKind::Endpoint {
                        base_url: format!("{}/v1", server.url),
                        model: "test".into(),
                        api_key: None,
                    },
                    Default::default(),
                    5,
                ));
                let report = agent
                    .turn(
                        "Investigate the source files and report findings",
                        &mut NullUi,
                    )
                    .unwrap();
                assert_eq!(report.outcome, expected, "{}", report.text);
                if expected == TurnOutcome::Completed {
                    assert_eq!(report.text, answer);
                } else {
                    assert_eq!(report.text, crate::agent::behavior::research::LIMIT_REASON);
                }
                assert_eq!(
                    agent
                        .session
                        .messages()
                        .iter()
                        .filter(|msg| msg["role"] == "tool")
                        .count(),
                    observation_rounds
                );
            },
        );
        let requests: Vec<_> = server
            .requests()
            .iter()
            .map(|raw| llm::fake::body(raw))
            .filter(|body| body["messages"].is_array())
            .collect();
        assert_eq!(
            requests.len(),
            observation_rounds + usize::from(expected == TurnOutcome::Completed)
        );
        let cued: Vec<_> = requests
            .iter()
            .enumerate()
            .filter_map(|(index, request)| {
                request["messages"]
                    .to_string()
                    .contains("research_progress")
                    .then_some(index)
            })
            .collect();
        assert_eq!(
            cued,
            [24],
            "send one cue before the final three available rounds"
        );
    }
}
