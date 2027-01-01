use super::*;
use crate::llm::tool_offer::Exposure;

#[test]
fn tool_offer_policy_captures_route_budget_and_surface_stability() {
    default_offer_tests::with_agent("[assistance]\ncompact_tools=true", |agent| {
        let deferred = agent.tool_offer_policy(Exposure::Deferred);
        assert_eq!(deferred.core_schema_budget, agent.core_schema_budget());
        assert_eq!(deferred.stable_offer, agent.stable_tool_offer());
        assert_eq!(deferred.preserve_surface, deferred.stable_offer);

        let allowed = agent.tool_offer_policy(Exposure::AllowedTools);
        assert!(allowed.preserve_surface);

        let plain = agent.tool_offer_policy(Exposure::Plain);
        assert!(!plain.preserve_surface);
    });
}

#[test]
fn compact_deferred_surface_tracks_loads_and_retained_references_only() {
    use super::default_offer_tests::{load_tools, with_default_agent};
    use crate::agent::run::public_tools;
    use crate::llm::tool_offer;

    let surface = |agent: &Agent<'_>, result: Option<&str>| {
        let offer = agent.schemas(&agent.offered()).unwrap();
        let mut request = Chat {
            messages: result
                .map(|text| json!({"role":"tool","tool_call_id":"call-load","content":text}))
                .into_iter()
                .collect(),
            tools: offer.clone(),
            temperature: 0.0,
            max_tokens: 16,
            seed: None,
        };
        agent
            .wire_tool_surface(Exposure::Deferred, &offer, &mut request)
            .unwrap();
        public_tools::project_request(agent, &mut request, &offer);
        request
    };
    let search = |chat: &Chat| {
        chat.tools
            .iter()
            .find(|tool| tool["function"]["name"] == "search")
            .map(tool_offer::mark_of)
    };
    with_default_agent(
        "[endpoint]\nbase_url='https://example.com/v1'\n[efficiency]\nenabled=true\ncompact_requests=true",
        |agent| {
            agent.modes.launch.unattended = true;
            let before = surface(agent, None);
            assert!(
                before
                    .tools
                    .iter()
                    .all(|tool| !tool_offer::mark_of(tool).deferred)
            );
            assert_eq!(search(&before), None);

            let load = load_tools(agent, json!({"names":["grep"]}));
            assert!(!load.is_error, "{}", load.text);
            let loaded = surface(agent, Some(&load.text));
            assert_eq!(tool_offer::references(&loaded.messages[0]), ["search"]);
            let mark = search(&loaded).unwrap();
            assert!(mark.callable && mark.deferred);
            // After compaction removes the load result the definition must be visible directly.
            assert_eq!(
                search(&surface(agent, None)),
                Some(tool_offer::Mark::CALLABLE)
            );

            agent.select_tools(&[], &["grep".into()]).unwrap();
            let retained = surface(agent, Some(&load.text));
            assert_eq!(tool_offer::references(&retained.messages[0]), ["search"]);
            let mark = search(&retained).unwrap();
            assert!(!mark.callable && mark.deferred);
            assert_eq!(surface(agent, None).tools, before.tools);
        },
    );
}
